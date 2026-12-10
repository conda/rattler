//! Configuration of the package cache: additional cache layers that are
//! queried before the tool's own package cache.
//!
//! ```toml
//! [package-cache]
//! validation = "fast"
//!
//! # A shared cache, e.g. on CVMFS or NFS, that is never written to.
//! [[package-cache.layers]]
//! path = "/cvmfs/software/conda-pkgs"
//! writable = false
//!
//! # A team cache that only serves (and stores) a subset of packages.
//! [[package-cache.layers]]
//! path = "/shared/team/pkgs"
//! include = ["pytorch", "cuda-toolkit"]
//! exclude = ["pytorch *cpu*"]
//! validation = "full"
//! ```
//!
//! The cache searches matching layers in order, then the tool's default cache.
//! On a miss, `writable = "detect"` (the default) tries the next layer if the
//! destination denies a write or is read-only. `writable = true` reports the
//! write error instead. Fetch errors never trigger fallback.

use std::path::PathBuf;

use rattler_conda_types::MatchSpec;
use serde::{Deserialize, Serialize};
use serde_with::{DisplayFromStr, serde_as};

use crate::config::{Config, MergeError, ValidationError};

/// How thoroughly the contents of a cached package are checked before it is
/// used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PackageCacheValidation {
    /// Only check that the package directory exists and contains a valid
    /// `index.json`.
    Skip,
    /// Check that all files of the package exist.
    Fast,
    /// Check that all files of the package exist and their hashes match.
    Full,
}

/// Write policy for an additional cache layer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheWritability {
    /// Try writing; fall back if the destination denies the write.
    #[default]
    #[serde(rename = "detect")]
    Detect,
    /// Require writes to succeed (`true`), or never write (`false`).
    #[serde(untagged)]
    Explicit(bool),
}

fn reject_read_only<'de, D: serde::Deserializer<'de>>(_: D) -> Result<(), D::Error> {
    Err(serde::de::Error::custom(
        "`read-only` was replaced by `writable`: use `writable = false` for `read-only = true`, or omit `writable` for `read-only = false`",
    ))
}

/// One additional layer of the package cache.
#[serde_as]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[expect(
    clippy::manual_non_exhaustive,
    reason = "the unit field rejects an obsolete key during deserialization"
)]
pub struct PackageCacheLayerConfig {
    /// The literal, absolute root directory of the layer.
    pub path: PathBuf,

    /// Write policy on cache misses. No writability probe is made at startup.
    #[serde(default, skip_serializing_if = "CacheWritability::is_detect")]
    pub writable: CacheWritability,

    // Unknown keys normally only warn. Never ignore an explicit write prohibition.
    #[serde(default, skip_serializing, deserialize_with = "reject_read_only")]
    read_only: (),

    /// Only packages matching one of these specs are read from or written to
    /// this layer. Empty means every package.
    #[serde_as(as = "Vec<DisplayFromStr>")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<MatchSpec>,

    /// Packages matching one of these specs are never read from or written
    /// to this layer. Takes precedence over `include`.
    #[serde_as(as = "Vec<DisplayFromStr>")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<MatchSpec>,

    /// Overrides the validation of the `package-cache` section for this
    /// layer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<PackageCacheValidation>,
}

impl PackageCacheLayerConfig {
    /// A layer with automatic writability detection and no package filters.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            writable: CacheWritability::Detect,
            read_only: (),
            include: Vec::new(),
            exclude: Vec::new(),
            validation: None,
        }
    }
}

impl CacheWritability {
    fn is_detect(&self) -> bool {
        *self == Self::Detect
    }
}

/// The `package-cache` section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct PackageCacheConfig {
    /// The validation used for every layer that does not set its own,
    /// including the tool's default package cache. Unset means the tool's
    /// default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation: Option<PackageCacheValidation>,

    /// Layers queried, in order, before the tool's default package cache.
    /// Omit to inherit a lower-precedence list; an explicit empty list clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<PackageCacheLayerConfig>>,
}

impl PackageCacheConfig {
    /// Whether nothing is configured.
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

impl Config for PackageCacheConfig {
    fn merge_config(self, other: &Self) -> Result<Self, MergeError> {
        Ok(Self {
            validation: other.validation.or(self.validation),
            layers: other.layers.clone().or(self.layers),
        })
    }

    fn validate(&self) -> Result<(), ValidationError> {
        if let Some(layer) = self
            .layers
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|layer| !layer.path.is_absolute())
        {
            return Err(ValidationError::InvalidValue(
                "package-cache.layers.path".to_string(),
                format!("layer path '{}' must be absolute", layer.path.display()),
            ));
        }
        Ok(())
    }

    fn keys(&self) -> Vec<String> {
        vec!["validation".to_string(), "layers".to_string()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(toml: &str) -> PackageCacheConfig {
        toml::from_str(toml).unwrap()
    }

    #[test]
    fn parses_layers() {
        let config = parse(
            r#"
validation = "fast"

[[layers]]
path = "/cvmfs/pkgs"
writable = false

[[layers]]
path = "/team/pkgs"
include = ["pytorch >=2", "cuda-toolkit"]
exclude = ["pytorch *cpu*"]
validation = "full"
"#,
        );
        assert_eq!(config.validation, Some(PackageCacheValidation::Fast));
        let Some([shared, team]) = config.layers.as_deref() else {
            panic!("expected two layers");
        };
        assert_eq!(shared.path, PathBuf::from("/cvmfs/pkgs"));
        assert_eq!(shared.writable, CacheWritability::Explicit(false));
        assert!(shared.include.is_empty());
        assert_eq!(shared.validation, None);
        assert_eq!(team.writable, CacheWritability::Detect);
        assert_eq!(
            team.include,
            ["pytorch >=2", "cuda-toolkit"].map(|s| s.parse::<MatchSpec>().unwrap())
        );
        assert_eq!(team.exclude.len(), 1);
        assert_eq!(team.validation, Some(PackageCacheValidation::Full));

        let rendered = toml::to_string(&config).unwrap();
        assert_eq!(parse(&rendered), config);
    }

    #[test]
    fn writability_config_syntax() {
        let parse = |value: &str| {
            toml::from_str::<PackageCacheLayerConfig>(&format!("path = '/cache'\n{value}"))
        };
        for (input, expected) in [
            ("", CacheWritability::Detect),
            ("writable = 'detect'", CacheWritability::Detect),
            ("writable = true", CacheWritability::Explicit(true)),
            ("writable = false", CacheWritability::Explicit(false)),
        ] {
            let layer = parse(input).unwrap();
            assert_eq!(layer.writable, expected);
            let rendered = toml::to_string(&layer).unwrap();
            assert_eq!(rendered.contains("writable"), !expected.is_detect());
            assert_eq!(
                toml::from_str::<PackageCacheLayerConfig>(&rendered).unwrap(),
                layer
            );
        }
        for invalid in ["'true'", "'false'", "'auto'", "1"] {
            assert!(parse(&format!("writable = {invalid}")).is_err());
        }
        assert!(
            parse("read-only = true")
                .unwrap_err()
                .to_string()
                .contains("writable = false")
        );
    }

    #[test]
    fn rejects_invalid_specs_and_modes() {
        assert!(toml::from_str::<PackageCacheConfig>("validation = \"thorough\"").is_err());
        assert!(
            toml::from_str::<PackageCacheConfig>(
                r#"
[[layers]]
path = "/pkgs"
include = ["python >=>3"]
"#
            )
            .is_err()
        );
    }

    #[test]
    fn merge_replaces_layers_as_a_whole() {
        let system = parse(
            r#"
validation = "full"
[[layers]]
path = "/a"
[[layers]]
path = "/b"
"#,
        );
        let user = parse(
            r#"
[[layers]]
path = "/c"
"#,
        );
        let merged = system.clone().merge_config(&user).unwrap();
        assert_eq!(merged.validation, Some(PackageCacheValidation::Full));
        assert_eq!(merged.layers, user.layers);

        let merged = system
            .clone()
            .merge_config(&parse("validation = \"skip\""))
            .unwrap();
        assert_eq!(merged.validation, Some(PackageCacheValidation::Skip));
        assert_eq!(merged.layers, system.layers);

        let cleared = system.merge_config(&parse("layers = []")).unwrap();
        assert_eq!(cleared.layers, Some(Vec::new()));
        assert_eq!(parse(&toml::to_string(&cleared).unwrap()), cleared);
    }

    #[test]
    fn requires_absolute_layer_paths() {
        for path in ["", "relative/cache", "~/cache", "$HOME/cache"] {
            let config = parse(&format!("[[layers]]\npath = '{path}'"));
            assert!(config.validate().is_err());
        }
        let layer = PackageCacheLayerConfig::new(std::env::temp_dir());
        assert!(
            PackageCacheConfig {
                layers: Some(vec![layer]),
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
    }
}
