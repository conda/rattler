//! The identity of a trusted publisher: the source repository whose CI
//! workflow signs a package or source archive.
//!
//! This is the format of [CEP 168](https://github.com/conda/ceps/pull/168)
//! and rattler-build recipes. A publisher has a compact string form,
//!
//! ```text
//! github:pallets(16748505)/flask(596892)@refs/tags/3.1.1
//! ```
//!
//! where the IDs in parentheses and the `@<ref>` suffix are optional. A
//! `#<path>` after the repository pins the workflow file that signed, in the
//! same order as the certificate identity
//! (`https://github.com/<owner>/<repo>/<path>@<ref>`):
//!
//! ```text
//! github:pallets/flask#.github/workflows/publish.yml@refs/tags/3.1.1
//! ```
//!
//! The mapping form can also pin the deployment environment:
//!
//! ```yaml
//! github: pallets/flask
//! workflow: .github/workflows/publish.yml
//! ref: refs/tags/3.1.1
//! repository_id: 596892
//! owner_id: 16748505
//! environment: release
//! ```

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use thiserror::Error;

/// The forge whose CI signs on behalf of a [`RepositoryPublisher`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PublisherProvider {
    /// GitHub Actions.
    GitHub,
    /// GitLab CI on gitlab.com.
    GitLab,
}

impl PublisherProvider {
    /// The web URL of the forge, which prefixes repository URLs.
    pub fn base_url(self) -> &'static str {
        match self {
            Self::GitHub => "https://github.com",
            Self::GitLab => "https://gitlab.com",
        }
    }

    /// The OIDC issuer of the forge's CI identity tokens.
    pub fn oidc_issuer(self) -> &'static str {
        match self {
            Self::GitHub => "https://token.actions.githubusercontent.com",
            Self::GitLab => "https://gitlab.com",
        }
    }
}

impl fmt::Display for PublisherProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
        })
    }
}

impl FromStr for PublisherProvider {
    type Err = ParsePublisherError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "github" => Ok(Self::GitHub),
            "gitlab" => Ok(Self::GitLab),
            other => Err(ParsePublisherError::UnknownProvider(other.to_string())),
        }
    }
}

/// A publisher identified by its source repository, such as
/// `github:pallets(16748505)/flask(596892)@refs/tags/3.1.1`.
///
/// Every field other than the provider, owner and repository is optional and,
/// when set, must equal the value recorded in an attestation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepositoryPublisher {
    /// The forge.
    pub provider: PublisherProvider,
    /// The repository owner (user, organization or GitLab group path).
    pub owner: String,
    /// The repository name.
    pub repo: String,
    /// The path of the signing workflow file relative to the repository root,
    /// e.g. `.github/workflows/publish.yml`. This is the workflow named in the
    /// certificate identity, so for a reusable workflow it is the called
    /// workflow, not the caller.
    pub workflow: Option<String>,
    /// The git ref the signing workflow ran on, e.g. `refs/tags/v1.0`.
    pub ref_constraint: Option<String>,
    /// The immutable numeric ID of the repository. Unlike the name, it does
    /// not move to a new repository when the original is renamed,
    /// transferred or deleted.
    pub repository_id: Option<String>,
    /// The immutable numeric ID of the repository owner.
    pub owner_id: Option<String>,
    /// The deployment environment the signing workflow ran in.
    pub environment: Option<String>,
}

/// An error parsing a [`RepositoryPublisher`].
#[derive(Debug, Clone, Error, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum ParsePublisherError {
    #[error("unknown publisher provider '{0}', expected 'github' or 'gitlab'")]
    UnknownProvider(String),
    #[error("invalid publisher '{0}', expected 'provider:owner/repo'")]
    InvalidFormat(String),
    #[error("invalid publisher '{0}', expected 'name(id)' with the ID last")]
    InvalidPinnedName(String),
    #[error("invalid publisher {key} '{id}', expected a numeric ID such as 596892")]
    InvalidId { key: &'static str, id: String },
    #[error(
        "invalid publisher repository '{0}', put the ref in the `ref` field instead of after `@`"
    )]
    RefInRepository(String),
    #[error(
        "invalid publisher repository '{0}', put the IDs in the `repository_id` and `owner_id` fields instead of in parentheses"
    )]
    IdsInRepository(String),
    #[error(
        "invalid publisher workflow '{0}', expected a path relative to the repository root without `@`"
    )]
    InvalidWorkflow(String),
    #[error(
        "invalid publisher repository '{0}', put the workflow in the `workflow` field instead of after `#`"
    )]
    WorkflowInRepository(String),
    #[error("invalid publisher, `{0}` must not be empty")]
    Empty(&'static str),
    #[error("invalid publisher, expected exactly one of `github` or `gitlab`")]
    MissingProvider,
}

impl RepositoryPublisher {
    /// Creates a publisher for `owner/repo` on `provider` without further
    /// constraints.
    pub fn new(
        provider: PublisherProvider,
        owner: impl Into<String>,
        repo: impl Into<String>,
    ) -> Self {
        Self {
            provider,
            owner: owner.into(),
            repo: repo.into(),
            workflow: None,
            ref_constraint: None,
            repository_id: None,
            owner_id: None,
            environment: None,
        }
    }

    /// The web URL of the repository, e.g. `https://github.com/pallets/flask`.
    pub fn repository_url(&self) -> String {
        format!("{}/{}/{}", self.provider.base_url(), self.owner, self.repo)
    }

    /// Builds a publisher from the fields of the mapping form. `owner_repo`
    /// is the value of the `github` or `gitlab` key and must carry neither a
    /// workflow, a ref nor IDs; those have their own fields.
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        provider: PublisherProvider,
        owner_repo: &str,
        workflow: Option<String>,
        ref_constraint: Option<String>,
        repository_id: Option<String>,
        owner_id: Option<String>,
        environment: Option<String>,
    ) -> Result<Self, ParsePublisherError> {
        if owner_repo.contains('@') {
            return Err(ParsePublisherError::RefInRepository(owner_repo.to_string()));
        }
        if owner_repo.contains(['(', ')']) {
            return Err(ParsePublisherError::IdsInRepository(owner_repo.to_string()));
        }
        if owner_repo.contains('#') {
            return Err(ParsePublisherError::WorkflowInRepository(
                owner_repo.to_string(),
            ));
        }
        if let Some(workflow) = &workflow {
            validate_workflow(workflow)?;
        }
        let mut publisher: Self = format!("{provider}:{owner_repo}").parse()?;
        for (key, id) in [("repository_id", &repository_id), ("owner_id", &owner_id)] {
            if let Some(id) = id {
                validate_numeric_id(key, id)?;
            }
        }
        if ref_constraint.as_deref() == Some("") {
            return Err(ParsePublisherError::Empty("ref"));
        }
        if environment.as_deref() == Some("") {
            return Err(ParsePublisherError::Empty("environment"));
        }
        publisher.workflow = workflow;
        publisher.ref_constraint = ref_constraint;
        publisher.repository_id = repository_id;
        publisher.owner_id = owner_id;
        publisher.environment = environment;
        Ok(publisher)
    }
}

impl fmt::Display for RepositoryPublisher {
    /// Formats the compact form, which [`FromStr`] reads back. The
    /// environment has no slot in the string and is appended as
    /// ` (environment: …)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let with_id = |name: &str, id: &Option<String>| match id {
            Some(id) => format!("{name}({id})"),
            None => name.to_string(),
        };
        write!(
            f,
            "{}:{}/{}",
            self.provider,
            with_id(&self.owner, &self.owner_id),
            with_id(&self.repo, &self.repository_id)
        )?;
        if let Some(workflow) = &self.workflow {
            write!(f, "#{workflow}")?;
        }
        if let Some(ref_constraint) = &self.ref_constraint {
            write!(f, "@{ref_constraint}")?;
        }
        if let Some(environment) = &self.environment {
            write!(f, " (environment: {environment})")?;
        }
        Ok(())
    }
}

impl FromStr for RepositoryPublisher {
    type Err = ParsePublisherError;

    /// Parses the compact form
    /// `provider:owner[(id)]/repo[(id)][#workflow][@ref]`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || ParsePublisherError::InvalidFormat(s.to_string());
        let (provider, rest) = s.split_once(':').ok_or_else(invalid)?;
        let provider: PublisherProvider = provider.parse()?;

        // The ref is everything after the first `@`: refs may contain `@`
        // themselves, owners and repositories may not.
        let (owner_repo, ref_constraint) = match rest.split_once('@') {
            Some((owner_repo, git_ref)) if !git_ref.is_empty() => {
                (owner_repo, Some(git_ref.to_string()))
            }
            Some(_) => return Err(ParsePublisherError::Empty("ref")),
            None => (rest, None),
        };
        let (owner_repo, workflow) = match owner_repo.split_once('#') {
            Some((owner_repo, workflow)) => {
                validate_workflow(workflow)?;
                (owner_repo, Some(workflow.to_string()))
            }
            None => (owner_repo, None),
        };
        // GitLab owners can be nested groups, so the repository is the last
        // segment.
        let (owner, repo) = owner_repo.rsplit_once('/').ok_or_else(invalid)?;
        let (owner, owner_id) = split_pinned_name(owner, "owner_id", s)?;
        let (repo, repository_id) = split_pinned_name(repo, "repository_id", s)?;
        if owner.is_empty() || repo.is_empty() {
            return Err(invalid());
        }
        Ok(Self {
            provider,
            owner: owner.to_string(),
            repo: repo.to_string(),
            workflow,
            ref_constraint,
            repository_id,
            owner_id,
            environment: None,
        })
    }
}

/// A workflow is a relative path. It cannot contain `@`, which separates the
/// ref, or `#`.
fn validate_workflow(workflow: &str) -> Result<(), ParsePublisherError> {
    if workflow.is_empty() {
        return Err(ParsePublisherError::Empty("workflow"));
    }
    if workflow.starts_with('/') || workflow.contains(['@', '#']) || workflow.ends_with('/') {
        return Err(ParsePublisherError::InvalidWorkflow(workflow.to_string()));
    }
    Ok(())
}

fn validate_numeric_id(key: &'static str, id: &str) -> Result<(), ParsePublisherError> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ParsePublisherError::InvalidId {
            key,
            id: id.to_string(),
        });
    }
    Ok(())
}

/// Splits `name(id)` into the name and the optional numeric ID.
fn split_pinned_name<'a>(
    part: &'a str,
    key: &'static str,
    s: &str,
) -> Result<(&'a str, Option<String>), ParsePublisherError> {
    let (name, id) = match part.split_once('(') {
        Some((name, rest)) => {
            let id = rest
                .strip_suffix(')')
                .ok_or_else(|| ParsePublisherError::InvalidPinnedName(s.to_string()))?;
            validate_numeric_id(key, id)?;
            (name, Some(id.to_string()))
        }
        None => (part, None),
    };
    if name.contains(['(', ')']) {
        return Err(ParsePublisherError::InvalidPinnedName(s.to_string()));
    }
    Ok((name, id))
}

/// A repository or owner ID, which TOML and YAML users may write as a number.
#[derive(Deserialize)]
#[serde(untagged)]
enum IdValue {
    Number(u64),
    String(String),
}

impl From<IdValue> for String {
    fn from(value: IdValue) -> Self {
        match value {
            IdValue::Number(n) => n.to_string(),
            IdValue::String(s) => s,
        }
    }
}

/// The mapping form. Keys are accepted in snake case, as in recipes, and in
/// kebab case, as in configuration files.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PublisherMapping {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    github: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gitlab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflow: Option<String>,
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    ref_constraint: Option<String>,
    #[serde(
        default,
        alias = "repository-id",
        deserialize_with = "deserialize_id",
        skip_serializing_if = "Option::is_none"
    )]
    repository_id: Option<String>,
    #[serde(
        default,
        alias = "owner-id",
        deserialize_with = "deserialize_id",
        skip_serializing_if = "Option::is_none"
    )]
    owner_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    environment: Option<String>,
}

fn deserialize_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<IdValue>::deserialize(deserializer)?.map(Into::into))
}

impl<'de> Deserialize<'de> for RepositoryPublisher {
    /// Accepts the compact string form or the mapping form.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        serde_untagged::UntaggedEnumVisitor::new()
            .expecting("a publisher string such as `github:owner/repo` or a publisher mapping")
            .string(|s| s.parse().map_err(serde_untagged::de::Error::custom))
            .map(|map| {
                let mapping: PublisherMapping = map.deserialize()?;
                let (provider, owner_repo) = match (mapping.github, mapping.gitlab) {
                    (Some(owner_repo), None) => (PublisherProvider::GitHub, owner_repo),
                    (None, Some(owner_repo)) => (PublisherProvider::GitLab, owner_repo),
                    _ => {
                        return Err(serde_untagged::de::Error::custom(
                            ParsePublisherError::MissingProvider,
                        ));
                    }
                };
                Self::from_parts(
                    provider,
                    &owner_repo,
                    mapping.workflow,
                    mapping.ref_constraint,
                    mapping.repository_id,
                    mapping.owner_id,
                    mapping.environment,
                )
                .map_err(serde_untagged::de::Error::custom)
            })
            .deserialize(deserializer)
    }
}

impl Serialize for RepositoryPublisher {
    /// Writes the compact string form, or the mapping form when an
    /// environment is pinned, which the string cannot express.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.environment.is_none() {
            return serializer.collect_str(self);
        }
        let owner_repo = format!("{}/{}", self.owner, self.repo);
        let (github, gitlab) = match self.provider {
            PublisherProvider::GitHub => (Some(owner_repo), None),
            PublisherProvider::GitLab => (None, Some(owner_repo)),
        };
        PublisherMapping {
            github,
            gitlab,
            workflow: self.workflow.clone(),
            ref_constraint: self.ref_constraint.clone(),
            repository_id: self.repository_id.clone(),
            owner_id: self.owner_id.clone(),
            environment: self.environment.clone(),
        }
        .serialize(serializer)
    }
}

/// A publisher accepted by an attestation policy.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TrustedPublisher {
    /// A source repository on a known forge, matched against the claims of
    /// the signing certificate.
    Repository(RepositoryPublisher),
    /// A raw certificate identity (Subject Alternative Name) pattern, in which
    /// `*` matches any sequence of characters, and optionally the OIDC issuer.
    /// For signers that are not a repository publisher.
    Certificate {
        /// The identity pattern.
        identity: String,
        /// The OIDC issuer URL, if constrained.
        issuer: Option<String>,
    },
}

impl fmt::Display for TrustedPublisher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Repository(publisher) => publisher.fmt(f),
            Self::Certificate { identity, issuer } => {
                write!(f, "{identity}")?;
                if let Some(issuer) = issuer {
                    write!(f, " (issuer: {issuer})")?;
                }
                Ok(())
            }
        }
    }
}

impl From<RepositoryPublisher> for TrustedPublisher {
    fn from(publisher: RepositoryPublisher) -> Self {
        Self::Repository(publisher)
    }
}

/// Expands the `github` and `gitlab` shorthands and checks that anything else
/// is an HTTP(S) URL.
fn parse_issuer(issuer: &str) -> Result<String, String> {
    match issuer {
        "github" => return Ok(PublisherProvider::GitHub.oidc_issuer().to_string()),
        "gitlab" => return Ok(PublisherProvider::GitLab.oidc_issuer().to_string()),
        _ => {}
    }
    match url::Url::parse(issuer) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.has_host() => {
            Ok(issuer.to_string())
        }
        _ => Err(format!(
            "invalid issuer '{issuer}', expected `github`, `gitlab` or an HTTP(S) issuer URL"
        )),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CertificateMapping {
    identity: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    issuer: Option<String>,
}

impl<'de> Deserialize<'de> for TrustedPublisher {
    /// Accepts a [`RepositoryPublisher`] in either form, or a mapping with an
    /// `identity` and an optional `issuer`.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("identity").is_none() {
            return RepositoryPublisher::deserialize(value)
                .map(Self::Repository)
                .map_err(D::Error::custom);
        }
        let mapping = CertificateMapping::deserialize(value).map_err(D::Error::custom)?;
        if mapping.identity.is_empty() {
            return Err(D::Error::custom(ParsePublisherError::Empty("identity")));
        }
        let issuer = mapping
            .issuer
            .as_deref()
            .map(parse_issuer)
            .transpose()
            .map_err(D::Error::custom)?;
        Ok(Self::Certificate {
            identity: mapping.identity,
            issuer,
        })
    }
}

impl Serialize for TrustedPublisher {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Repository(publisher) => publisher.serialize(serializer),
            Self::Certificate { identity, issuer } => CertificateMapping {
                identity: identity.clone(),
                issuer: issuer.clone(),
            }
            .serialize(serializer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_the_compact_form() {
        let publisher: RepositoryPublisher =
            "github:pallets(16748505)/flask(596892)@refs/tags/3.1.1"
                .parse()
                .unwrap();
        assert_eq!(publisher.provider, PublisherProvider::GitHub);
        assert_eq!(publisher.owner, "pallets");
        assert_eq!(publisher.repo, "flask");
        assert_eq!(publisher.owner_id.as_deref(), Some("16748505"));
        assert_eq!(publisher.repository_id.as_deref(), Some("596892"));
        // Only the first `@` separates the ref.
        let publisher: RepositoryPublisher = "github:org/repo@refs/heads/x@y".parse().unwrap();
        assert_eq!(publisher.ref_constraint.as_deref(), Some("refs/heads/x@y"));
        assert_eq!(publisher.to_string(), "github:org/repo@refs/heads/x@y");
        // GitLab subgroups belong to the owner.
        let publisher: RepositoryPublisher = "gitlab:group/sub/project".parse().unwrap();
        assert_eq!(publisher.owner, "group/sub");
        assert_eq!(publisher.repo, "project");
    }

    #[test]
    fn parses_the_workflow_with_and_without_a_ref() {
        let input = "github:org(1)/repo(2)#.github/workflows/publish.yml@refs/tags/v1@x";
        let publisher: RepositoryPublisher = input.parse().unwrap();
        assert_eq!(publisher.repo, "repo");
        assert_eq!(publisher.repository_id.as_deref(), Some("2"));
        assert_eq!(
            publisher.workflow.as_deref(),
            Some(".github/workflows/publish.yml")
        );
        assert_eq!(publisher.ref_constraint.as_deref(), Some("refs/tags/v1@x"));
        assert_eq!(publisher.to_string(), input);

        let publisher: RepositoryPublisher =
            "gitlab:group/sub/project#.gitlab-ci.yml".parse().unwrap();
        assert_eq!(publisher.owner, "group/sub");
        assert_eq!(publisher.workflow.as_deref(), Some(".gitlab-ci.yml"));
        assert_eq!(publisher.ref_constraint, None);
    }

    #[test]
    fn rejects_malformed_strings() {
        for input in [
            "pallets/flask",
            "codeberg:org/repo",
            "github:flask",
            "github:/flask",
            "github:org/repo@",
            "github:org(abc)/repo",
            "github:org(1/repo",
            "github:org/re(1)po",
            "github:org/repo#",
            "github:org/repo#/abs.yml",
            "github:org/repo#a#b.yml",
            "github:org#x/repo",
        ] {
            assert!(
                input.parse::<RepositoryPublisher>().is_err(),
                "{input} should not parse"
            );
        }
    }

    #[test]
    fn deserializes_both_forms() {
        #[derive(Deserialize)]
        struct Doc {
            publishers: Vec<RepositoryPublisher>,
        }
        let doc: Doc = toml::from_str(
            r#"
            publishers = [
                "github:org/a",
                { github = "org/b", workflow = ".github/workflows/p.yml", ref = "refs/tags/v1", repository-id = 42, owner_id = "7", environment = "release" },
            ]
            "#,
        )
        .unwrap();
        assert_eq!(
            doc.publishers[0],
            RepositoryPublisher::new(PublisherProvider::GitHub, "org", "a")
        );
        assert_eq!(
            doc.publishers[1].to_string(),
            "github:org(7)/b(42)#.github/workflows/p.yml@refs/tags/v1 (environment: release)"
        );

        for invalid in [
            r#"publishers = [{ github = "org/b", gitlab = "org/b" }]"#,
            r#"publishers = [{ github = "org/b@refs/tags/v1" }]"#,
            r#"publishers = [{ github = "org/b", repository-id = "x" }]"#,
            r#"publishers = [{ github = "org/b#x.yml" }]"#,
            r#"publishers = [{ github = "org/b", workflow = "x.yml@main" }]"#,
            r#"publishers = [{ github = "org/b", job = "x" }]"#,
        ] {
            assert!(toml::from_str::<Doc>(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn trusted_publisher_accepts_repositories_and_certificate_identities() {
        #[derive(Deserialize)]
        struct Doc {
            publishers: Vec<TrustedPublisher>,
        }
        let doc: Doc = toml::from_str(
            r#"
            publishers = [
                "github:org/a",
                { gitlab = "group/b" },
                { identity = "https://github.com/org/*", issuer = "github" },
                { identity = "*" },
            ]
            "#,
        )
        .unwrap();
        assert_eq!(
            doc.publishers,
            vec![
                RepositoryPublisher::new(PublisherProvider::GitHub, "org", "a").into(),
                RepositoryPublisher::new(PublisherProvider::GitLab, "group", "b").into(),
                TrustedPublisher::Certificate {
                    identity: "https://github.com/org/*".to_string(),
                    issuer: Some("https://token.actions.githubusercontent.com".to_string()),
                },
                TrustedPublisher::Certificate {
                    identity: "*".to_string(),
                    issuer: None,
                },
            ]
        );
        for invalid in [
            r#"publishers = [{ identity = "x", issuer = "not a url" }]"#,
            r#"publishers = [{ identity = "x", github = "org/a" }]"#,
            r#"publishers = [{ identity = "" }]"#,
        ] {
            assert!(toml::from_str::<Doc>(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn serializes_to_the_form_that_holds_every_field() {
        let mut publisher = RepositoryPublisher::new(PublisherProvider::GitHub, "org", "repo");
        publisher.repository_id = Some("42".to_string());
        publisher.workflow = Some(".github/workflows/p.yml".to_string());
        assert_eq!(
            serde_json::to_value(&publisher).unwrap(),
            serde_json::json!("github:org/repo(42)#.github/workflows/p.yml")
        );
        publisher.environment = Some("release".to_string());
        let value = serde_json::to_value(&publisher).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "github": "org/repo",
                "workflow": ".github/workflows/p.yml",
                "repository_id": "42",
                "environment": "release"
            })
        );
        assert_eq!(
            serde_json::from_value::<RepositoryPublisher>(value).unwrap(),
            publisher
        );
    }
}
