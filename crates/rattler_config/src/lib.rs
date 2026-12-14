//! `rattler_config` is the shared configuration model of the rattler
//! ecosystem: the same `config.toml` keys are understood by pixi,
//! rattler-build, rattler-index and any other tool built on rattler.
//!
//! # Extending the configuration
//!
//! Tools plug their own keys into the shared model by defining an
//! *extension* struct and using it as the type parameter of
//! [`config::ConfigBase`]. Extension keys live at the top level of the same
//! TOML document, next to the shared keys:
//!
//! ```rust
//! use rattler_config::config::{Config, ConfigBase, MergeError};
//! use serde::{Deserialize, Serialize};
//!
//! /// Keys that only make sense for *my* tool.
//! #[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
//! #[serde(rename_all = "kebab-case")]
//! pub struct MyToolConfig {
//!     #[serde(default, skip_serializing_if = "Option::is_none")]
//!     pub fancy_output: Option<bool>,
//! }
//!
//! impl Config for MyToolConfig {
//!     fn merge_config(self, other: &Self) -> Result<Self, MergeError> {
//!         Ok(Self {
//!             fancy_output: other.fancy_output.or(self.fancy_output),
//!         })
//!     }
//!
//!     // `validate` and `keys` have sensible defaults, override as needed.
//!     fn keys(&self) -> Vec<String> {
//!         vec!["fancy-output".to_string()]
//!     }
//! }
//!
//! pub type MyConfig = ConfigBase<MyToolConfig>;
//!
//! let (config, unused_keys) = MyConfig::from_toml_str(
//!     r#"
//!     default-channels = ["conda-forge"]
//!     fancy-output = true
//!     definitely-a-typo = 1
//!     "#,
//! )
//! .unwrap();
//! assert_eq!(config.default_channels.as_ref().map(Vec::len), Some(1));
//! assert_eq!(config.extensions.fancy_output, Some(true));
//! assert!(unused_keys.contains("definitely-a-typo"));
//! ```
//!
//! Extensions must not use `#[serde(deny_unknown_fields)]`: every extension
//! is deserialized from the full configuration document and has to tolerate
//! the shared keys (and the keys of sibling tools).
//!
//! # Loading
//!
//! [`config::ConfigBase::load_from_files`] merges a list of files in order
//! (later files win) and validates the result.
//! [`config::ConfigBase::load_from_default_locations`] does the same for the
//! conventional locations described in [`locations`]: the shared `rattler`
//! configuration files, which every rattler-based tool reads and which may
//! only contain the [`config::CommonConfig`] keys, layered with the tool's
//! own files. This is how tools share one configuration without reading
//! each other's files.
//!
//! # Editing
//!
//! With the `edit` feature (enabled by default), [`config::ConfigBase::set`]
//! sets or unsets any key — including extension keys — by its dotted TOML
//! path, and [`config::ConfigBase::save`] writes the configuration back to
//! disk.

pub mod config;
#[cfg(feature = "edit")]
pub mod edit;
pub mod locations;

pub use config::{CommonConfig, Config, ConfigBase, LoadError, MergeError, NoExtension};
pub use locations::{
    ConfigLayer, ConfigLocation, ConfigPath, SystemConfigError, SystemConfigPath, UntrustedReason,
};

#[cfg(test)]
mod tests {
    use crate::config::build::PackageFormatAndCompression;
    use crate::config::s3::S3AddressingStyle;
    use crate::config::tls::TlsRootCerts;
    use crate::config::{CommonConfig, Config, ConfigBase, MergeError, ValidationError};
    use serde::{Deserialize, Serialize};
    use std::collections::HashMap;
    use std::path::PathBuf;
    use tempfile::TempDir;
    use url::Url;

    // Test extension for comprehensive testing
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
    pub struct TestExtension {
        #[serde(default)]
        pub custom_field: Option<String>,
        #[serde(default)]
        pub numeric_field: Option<u32>,
        #[serde(default)]
        pub bool_field: Option<bool>,
        #[serde(default)]
        pub array_field: Vec<String>,
        #[serde(default)]
        pub nested: HashMap<String, String>,
    }

    impl Config for TestExtension {
        fn merge_config(self, other: &Self) -> Result<Self, MergeError> {
            Ok(Self {
                custom_field: other.custom_field.clone().or(self.custom_field),
                numeric_field: other.numeric_field.or(self.numeric_field),
                bool_field: other.bool_field.or(self.bool_field),
                array_field: if other.array_field.is_empty() {
                    self.array_field
                } else {
                    other.array_field.clone()
                },
                nested: self
                    .nested
                    .into_iter()
                    .chain(other.nested.iter().map(|(k, v)| (k.clone(), v.clone())))
                    .collect(),
            })
        }

        fn validate(&self) -> Result<(), ValidationError> {
            if let Some(numeric) = self.numeric_field
                && numeric > 100
            {
                return Err(ValidationError::InvalidValue(
                    "numeric_field".to_string(),
                    "must be <= 100".to_string(),
                ));
            }
            Ok(())
        }

        fn keys(&self) -> Vec<String> {
            vec![
                "custom_field".to_string(),
                "numeric_field".to_string(),
                "bool_field".to_string(),
                "array_field".to_string(),
                "nested".to_string(),
            ]
        }
    }

    type TestConfig = ConfigBase<TestExtension>;

    #[test]
    fn test_config_default() {
        let config = TestConfig::default();
        assert_eq!(config.default_channels, None);
        assert_eq!(config.authentication_override_file, None);
        assert_eq!(config.tls_no_verify, None);
        assert_eq!(config.tls_root_certs, None);
        assert!(config.mirrors.is_empty());
        assert!(config.s3_options.0.is_empty());
        assert_eq!(config.extensions, TestExtension::default());
    }

    #[test]
    fn test_edit_basic_config_values() {
        let mut config = TestConfig::default();

        // Test editing default channels
        config
            .set(
                "default-channels",
                Some(r#"["conda-forge", "bioconda"]"#.to_string()),
            )
            .unwrap();
        assert_eq!(
            config.default_channels.as_ref().map(std::vec::Vec::len),
            Some(2)
        );

        // Test editing authentication override file
        config
            .set(
                "authentication-override-file",
                Some("/path/to/auth".to_string()),
            )
            .unwrap();
        assert_eq!(
            config.authentication_override_file,
            Some(PathBuf::from("/path/to/auth"))
        );

        // Test editing TLS verification
        config
            .set("tls-no-verify", Some("true".to_string()))
            .unwrap();
        assert_eq!(config.tls_no_verify, Some(true));

        // Test editing TLS root certificates
        config
            .set("tls-root-certs", Some("system".to_string()))
            .unwrap();
        assert_eq!(config.tls_root_certs, Some(TlsRootCerts::System));

        // Test editing mirrors
        config
            .set(
                "mirrors",
                Some(r#"{"https://conda.anaconda.org": ["https://mirror1.com", "https://mirror2.com"]}"#.to_string()),
            )
            .unwrap();
        assert_eq!(config.mirrors.len(), 1);
    }

    #[test]
    fn test_edit_extension_values() {
        let mut config = TestConfig::default();

        // Extension keys are editable without any extension-specific code.
        config
            .set("custom_field", Some("hello".to_string()))
            .unwrap();
        assert_eq!(config.extensions.custom_field, Some("hello".to_string()));

        config.set("numeric_field", Some("42".to_string())).unwrap();
        assert_eq!(config.extensions.numeric_field, Some(42));

        // ... and can be unset again.
        config.set("custom_field", None).unwrap();
        assert_eq!(config.extensions.custom_field, None);
    }

    #[test]
    fn test_edit_concurrency_config() {
        let mut config = TestConfig::default();

        // Test editing concurrency solves
        config
            .set("concurrency.solves", Some("5".to_string()))
            .unwrap();
        assert_eq!(config.concurrency.solves, 5);

        // Test editing concurrency downloads
        config
            .set("concurrency.downloads", Some("10".to_string()))
            .unwrap();
        assert_eq!(config.concurrency.downloads, 10);
    }

    #[test]
    fn test_edit_repodata_config() {
        let mut config = TestConfig::default();

        // Test editing individual repodata config fields
        config
            .set("repodata-config.disable-bzip2", Some("false".to_string()))
            .unwrap();
        assert_eq!(config.repodata_config.default.disable_bzip2, Some(false));

        config
            .set("repodata-config.disable-zstd", Some("true".to_string()))
            .unwrap();
        assert_eq!(config.repodata_config.default.disable_zstd, Some(true));

        config
            .set("repodata-config.disable-sharded", Some("false".to_string()))
            .unwrap();
        assert_eq!(config.repodata_config.default.disable_sharded, Some(false));
    }

    #[test]
    fn test_edit_proxy_config() {
        let mut config = TestConfig::default();

        // Test editing proxy URLs
        config
            .set(
                "proxy-config.https",
                Some("https://proxy.example.com:8080".to_string()),
            )
            .unwrap();
        assert_eq!(
            config.proxy_config.https,
            Some(Url::parse("https://proxy.example.com:8080").unwrap())
        );

        config
            .set(
                "proxy-config.http",
                Some("http://proxy.example.com:8080".to_string()),
            )
            .unwrap();
        assert_eq!(
            config.proxy_config.http,
            Some(Url::parse("http://proxy.example.com:8080").unwrap())
        );

        // Test editing non-proxy hosts
        config
            .set(
                "proxy-config.non-proxy-hosts",
                Some(r#"["localhost", "127.0.0.1"]"#.to_string()),
            )
            .unwrap();
        assert_eq!(config.proxy_config.non_proxy_hosts.len(), 2);
    }

    #[test]
    fn test_edit_s3_options() {
        let mut config = TestConfig::default();

        // First add a bucket configuration
        config
            .set(
                "s3-options.mybucket",
                Some(r#"{"endpoint-url": "https://s3.example.com", "region": "us-west-2", "addressing-style": "path"}"#.to_string()),
            )
            .unwrap();

        // Verify the bucket was added
        assert!(config.s3_options.0.contains_key("mybucket"));
        let bucket_config = &config.s3_options.0["mybucket"];
        assert_eq!(
            bucket_config.endpoint_url,
            Url::parse("https://s3.example.com").unwrap()
        );
        assert_eq!(bucket_config.region, "us-west-2");
        assert_eq!(bucket_config.addressing_style, S3AddressingStyle::Path);

        // Test editing individual bucket properties
        config
            .set(
                "s3-options.mybucket.region",
                Some("eu-central-1".to_string()),
            )
            .unwrap();
        assert_eq!(config.s3_options.0["mybucket"].region, "eu-central-1");

        config
            .set(
                "s3-options.mybucket.endpoint-url",
                Some("https://s3.eu-central-1.amazonaws.com".to_string()),
            )
            .unwrap();
        assert_eq!(
            config.s3_options.0["mybucket"].endpoint_url,
            Url::parse("https://s3.eu-central-1.amazonaws.com").unwrap()
        );

        config
            .set(
                "s3-options.mybucket.addressing-style",
                Some("virtual-host".to_string()),
            )
            .unwrap();
        assert_eq!(
            config.s3_options.0["mybucket"].addressing_style,
            S3AddressingStyle::VirtualHost
        );
    }

    #[test]
    fn test_edit_run_post_link_scripts() {
        let mut config = TestConfig::default();

        config
            .set("run-post-link-scripts", Some("insecure".to_string()))
            .unwrap();
        assert!(config.run_post_link_scripts.is_some());
    }

    #[test]
    fn test_config_merge() {
        let config1 = TestConfig {
            common: CommonConfig {
                default_channels: Some(vec!["conda-forge".parse().unwrap()]),
                tls_no_verify: Some(false),
                tls_root_certs: Some(TlsRootCerts::Webpki),
                ..Default::default()
            },
            extensions: TestExtension {
                custom_field: Some("original".to_string()),
                numeric_field: Some(42),
                ..Default::default()
            },
            ..Default::default()
        };

        let config2 = TestConfig {
            common: CommonConfig {
                default_channels: Some(vec!["bioconda".parse().unwrap()]),
                authentication_override_file: Some(PathBuf::from("/new/auth")),
                tls_root_certs: Some(TlsRootCerts::System),
                ..Default::default()
            },
            extensions: TestExtension {
                custom_field: Some("updated".to_string()),
                bool_field: Some(true),
                array_field: vec!["item1".to_string(), "item2".to_string()],
                ..Default::default()
            },
            ..Default::default()
        };

        let merged = config1.merge_config(&config2).unwrap();

        // The second config should take priority for overlapping fields
        assert_eq!(
            merged.default_channels.as_ref().map(std::vec::Vec::len),
            Some(1)
        );
        assert_eq!(
            merged.default_channels.as_ref().map(|v| v[0].to_string()),
            Some("bioconda".to_string())
        );
        assert_eq!(
            merged.authentication_override_file,
            Some(PathBuf::from("/new/auth"))
        );
        assert_eq!(merged.tls_no_verify, Some(false)); // from config1
        assert_eq!(merged.tls_root_certs, Some(TlsRootCerts::System));

        // Extension fields should be merged properly
        assert_eq!(merged.extensions.custom_field, Some("updated".to_string())); // from config2
        assert_eq!(merged.extensions.numeric_field, Some(42)); // from config1
        assert_eq!(merged.extensions.bool_field, Some(true)); // from config2
        assert_eq!(merged.extensions.array_field.len(), 2); // from config2
    }

    #[test]
    fn test_from_toml_str_reports_unused_keys() {
        let toml = r#"
            default-channels = ["conda-forge"]
            custom_field = "consumed by the extension"
            definitely-a-typo = true

            [concurrency]
            solves = 3
            bogus = 1

            [repodata-config]
            disable-bzip2 = true
            disable-jlap = true
        "#;

        let (config, unused) = TestConfig::from_toml_str(toml).unwrap();

        // Values consumed by either the common config or the extension.
        assert_eq!(config.default_channels.as_ref().map(Vec::len), Some(1));
        assert_eq!(
            config.extensions.custom_field.as_deref(),
            Some("consumed by the extension")
        );
        assert_eq!(config.concurrency.solves, 3);
        assert_eq!(config.repodata_config.default.disable_bzip2, Some(true));

        // Keys nobody understands are reported, at full depth.
        assert!(unused.contains("definitely-a-typo"));
        assert!(unused.contains("concurrency.bogus"));
        assert!(unused.contains("repodata-config.disable-jlap"));

        // Known keys are not reported.
        assert!(!unused.iter().any(|k| k.starts_with("default-channels")));
        assert!(!unused.contains("custom_field"));
    }

    #[test]
    fn test_no_extension_reports_extension_keys_as_unused() {
        let toml = r#"
            default-channels = ["conda-forge"]
            custom_field = "nobody consumes this"
        "#;

        let (_, unused) = ConfigBase::<crate::NoExtension>::from_toml_str(toml).unwrap();
        assert!(unused.contains("custom_field"));
    }

    #[test]
    fn test_from_toml_str_shared_rejects_extension_keys() {
        let toml = r#"
            default-channels = ["conda-forge"]
            tls-no-verify = true
            custom_field = "an extension key"
            definitely-a-typo = true
        "#;

        let (config, unused) = TestConfig::from_toml_str_shared(toml).unwrap();

        // Common keys are consumed as usual.
        assert_eq!(config.default_channels.as_ref().map(Vec::len), Some(1));
        assert_eq!(config.tls_no_verify, Some(true));

        // A shared file means the same thing to every tool: extension keys
        // are reported as unused even though the extension knows them, and
        // the extension stays at its default.
        assert!(unused.contains("custom_field"));
        assert!(unused.contains("definitely-a-typo"));
        assert_eq!(config.extensions, TestExtension::default());
    }

    #[test]
    fn test_load_from_locations_layers_shared_and_tool_files() {
        use crate::locations::{ConfigLayer, ConfigLocation, ConfigPath};

        let temp_dir = TempDir::new().unwrap();
        let shared_path = temp_dir.path().join("shared.toml");
        let tool_path = temp_dir.path().join("tool.toml");
        std::fs::write(
            &shared_path,
            r#"
            default-channels = ["conda-forge"]
            tls-no-verify = true
            "#,
        )
        .unwrap();
        std::fs::write(
            &tool_path,
            r#"
            default-channels = ["bioconda"]
            custom_field = "tool files accept extension keys"
            "#,
        )
        .unwrap();

        let config = TestConfig::load_from_locations([
            ConfigLocation {
                path: ConfigPath::User(shared_path.clone()),
                layer: ConfigLayer::Shared,
            },
            ConfigLocation {
                path: ConfigPath::User(tool_path.clone()),
                layer: ConfigLayer::Tool,
            },
        ])
        .unwrap();

        // The tool file wins where both set a key…
        assert_eq!(
            config.default_channels.as_ref().and_then(|c| c.first()),
            Some(&"bioconda".parse().unwrap())
        );
        // …values only in the shared file are kept…
        assert_eq!(config.tls_no_verify, Some(true));
        // …and extension keys from the tool file are consumed.
        assert_eq!(
            config.extensions.custom_field.as_deref(),
            Some("tool files accept extension keys")
        );
        assert_eq!(config.loaded_from, vec![shared_path, tool_path]);
    }

    #[test]
    fn test_validation_recurses_into_extension() {
        let toml = "numeric_field = 101";
        let (config, _) = TestConfig::from_toml_str(toml).unwrap();
        assert!(config.validate().is_err());

        let toml = "[concurrency]\nsolves = 0";
        let (config, _) = TestConfig::from_toml_str(toml).unwrap();
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_extend_config_with_new_s3_buckets() {
        let mut config = TestConfig::default();

        // Add multiple S3 bucket configurations
        config
            .set(
                "s3-options.production",
                Some(r#"{"endpoint-url": "https://s3.amazonaws.com", "region": "us-east-1", "addressing-style": "virtual-host"}"#.to_string()),
            )
            .unwrap();

        config
            .set(
                "s3-options.development",
                Some(r#"{"endpoint-url": "https://minio.dev.example.com", "region": "dev-region", "addressing-style": "path"}"#.to_string()),
            )
            .unwrap();

        config
            .set(
                "s3-options.staging",
                Some(r#"{"endpoint-url": "https://s3.staging.example.com", "region": "us-west-2", "addressing-style": "virtual-host"}"#.to_string()),
            )
            .unwrap();

        assert_eq!(config.s3_options.0.len(), 3);
        assert!(config.s3_options.0.contains_key("production"));
        assert!(config.s3_options.0.contains_key("development"));
        assert!(config.s3_options.0.contains_key("staging"));

        // Verify different configurations
        assert_eq!(config.s3_options.0["production"].region, "us-east-1");
        assert_eq!(
            config.s3_options.0["development"].addressing_style,
            S3AddressingStyle::Path
        );
        assert_eq!(
            config.s3_options.0["staging"].endpoint_url,
            Url::parse("https://s3.staging.example.com").unwrap()
        );
    }

    #[test]
    fn test_extend_config_with_multiple_mirrors() {
        let mut config = TestConfig::default();

        // Add multiple mirror configurations
        config
            .set(
                "mirrors",
                Some(r#"{
                    "https://conda.anaconda.org": ["https://mirror1.com", "https://mirror2.com"],
                    "https://repo.continuum.io": ["https://fast-mirror.net"],
                    "https://conda-forge.org": ["https://mirror.conda-forge.org", "https://backup.conda-forge.org"]
                }"#.to_string()),
            )
            .unwrap();

        assert_eq!(config.mirrors.len(), 3);

        let anaconda_mirrors = &config.mirrors[&Url::parse("https://conda.anaconda.org").unwrap()];
        assert_eq!(anaconda_mirrors.len(), 2);
        assert!(anaconda_mirrors.contains(&Url::parse("https://mirror1.com").unwrap()));

        let continuum_mirrors = &config.mirrors[&Url::parse("https://repo.continuum.io").unwrap()];
        assert_eq!(continuum_mirrors.len(), 1);

        let conda_forge_mirrors = &config.mirrors[&Url::parse("https://conda-forge.org").unwrap()];
        assert_eq!(conda_forge_mirrors.len(), 2);
    }

    #[test]
    fn test_multichannels() {
        let toml = r#"
            default-channels = ["conda-forge", "defaults"]

            [multichannels]
            defaults = ["https://repo.anaconda.com/pkgs/main", "https://repo.anaconda.com/pkgs/r"]
        "#;
        let (config, unused) = TestConfig::from_toml_str(toml).unwrap();
        assert!(unused.is_empty());
        config.validate().unwrap();
        assert_eq!(config.multichannels["defaults"].len(), 2);

        let resolved: Vec<_> = config
            .default_channels
            .clone()
            .unwrap()
            .into_iter()
            .map(|channel| config.resolve_channel(channel).unwrap())
            .collect();
        assert_eq!(resolved[0].multi_channel_name(), None);
        assert_eq!(resolved[1].multi_channel_name(), Some("defaults"));
        assert_eq!(
            resolved[1].channels()[1].base_url.as_str(),
            "https://repo.anaconda.com/pkgs/r/"
        );

        // Serializing keeps the table.
        let (roundtrip, _) = TestConfig::from_toml_str(&config.to_toml().unwrap()).unwrap();
        assert_eq!(roundtrip.multichannels, config.multichannels);
    }

    #[test]
    fn test_multichannels_merge_replaces_per_name() {
        let (base, _) = TestConfig::from_toml_str(
            r#"
            [multichannels]
            defaults = ["https://repo.anaconda.com/pkgs/main", "https://repo.anaconda.com/pkgs/r"]
            corp = ["https://corp.example.com/main"]
            "#,
        )
        .unwrap();
        let (other, _) = TestConfig::from_toml_str(
            r#"
            [multichannels]
            defaults = ["https://mirror.example.com/pkgs/main"]
            "#,
        )
        .unwrap();
        let merged = base.merge_config(&other).unwrap();
        assert_eq!(
            merged.multichannels["defaults"],
            vec!["https://mirror.example.com/pkgs/main".parse().unwrap()]
        );
        assert_eq!(merged.multichannels["corp"].len(), 1);
    }

    #[test]
    fn test_multichannels_validation() {
        for toml in [
            "[multichannels]\nempty = []",
            "[multichannels]\ndefaults = [\"conda-forge\", \"conda-forge\"]",
            "[multichannels]\ncorp = [\"defaults\"]\ndefaults = [\"conda-forge\"]",
            "[multichannels]\n\"a/b\" = [\"conda-forge\"]",
            "[multichannels]\ndefaults = [\"conda-forge\", \"\"]",
            "[multichannels]\ndefaults = [\"conda-forge[linux-64]\"]",
            // The same channel written differently.
            "[multichannels]\ndefaults = [\"conda-forge\", \"https://conda.anaconda.org/conda-forge\"]",
        ] {
            let (config, _) = TestConfig::from_toml_str(toml).unwrap();
            assert!(
                matches!(
                    config.validate(),
                    Err(ValidationError::InvalidValue(ref key, _)) if key.starts_with("multichannels.")
                ),
                "{toml}"
            );
        }
    }

    #[test]
    fn test_edit_multichannels() {
        let mut config = TestConfig::default();
        config
            .set(
                "multichannels.defaults",
                Some(
                    r#"["https://repo.anaconda.com/pkgs/main", "https://repo.anaconda.com/pkgs/r"]"#
                        .to_string(),
                ),
            )
            .unwrap();
        assert_eq!(config.multichannels["defaults"].len(), 2);

        config.set("multichannels.defaults", None).unwrap();
        assert!(config.multichannels.is_empty());

        // Invalid definitions are refused and leave the configuration as is.
        for (key, value) in [
            ("multichannels.empty", "[]"),
            ("multichannels.self", r#"["self"]"#),
            ("multichannels.dup", r#"["conda-forge", "conda-forge"]"#),
            ("multichannels.\"a/b\"", r#"["conda-forge"]"#),
        ] {
            assert!(
                matches!(
                    config.set(key, Some(value.to_string())),
                    Err(crate::edit::ConfigEditError::InvalidValue { .. })
                ),
                "{key} = {value}"
            );
            assert!(config.multichannels.is_empty(), "{key} = {value}");
        }
    }

    #[test]
    fn test_edit_exclude_newer() {
        use crate::config::exclude_newer::{ExcludeNewerConfig, ExcludeNewerExemption};

        let mut config = TestConfig::default();

        // A plain value is a cutoff.
        config.set("exclude-newer", Some("7d".to_string())).unwrap();
        assert_eq!(
            config.exclude_newer,
            Some(ExcludeNewerConfig::from_cutoff("7d".parse().unwrap()))
        );

        // A table is given as JSON.
        config
            .set(
                "exclude-newer",
                Some(r#"{"cutoff": "14d", "exemptions": {"ruff": "*"}}"#.to_string()),
            )
            .unwrap();
        let exclude_newer = config.exclude_newer.as_ref().unwrap();
        assert_eq!(exclude_newer.cutoff, "14d");
        assert_eq!(exclude_newer.exemptions.len(), 1);

        // The cutoff of the table can be set on its own.
        config
            .set("exclude-newer.cutoff", Some("1d".to_string()))
            .unwrap();
        let exclude_newer = config.exclude_newer.as_ref().unwrap();
        assert_eq!(exclude_newer.cutoff, "1d");
        assert_eq!(exclude_newer.exemptions.len(), 1);

        // An exemption that looks like a number is kept as a version.
        config
            .set("exclude-newer.exemptions.ruff", Some("1.10".to_string()))
            .unwrap();
        assert_eq!(
            config.exclude_newer.as_ref().unwrap().exemptions
                [&rattler_conda_types::PackageName::new_unchecked("ruff")],
            ExcludeNewerExemption::from_version(
                rattler_conda_types::VersionSpec::from_str(
                    "1.10",
                    rattler_conda_types::ParseStrictness::Lenient
                )
                .unwrap()
            )
        );

        // Exemptions can be added to a bare cutoff key by key, which keeps the
        // cutoff.
        config.set("exclude-newer", Some("7d".to_string())).unwrap();
        config
            .set("exclude-newer.exemptions.ruff", Some("*".to_string()))
            .unwrap();
        let exclude_newer = config.exclude_newer.as_ref().unwrap();
        assert_eq!(exclude_newer.cutoff, "7d");
        assert_eq!(
            exclude_newer.exemptions[&rattler_conda_types::PackageName::new_unchecked("ruff")],
            ExcludeNewerExemption::from_version(rattler_conda_types::VersionSpec::Any)
        );

        // So can the cutoff.
        config.set("exclude-newer", Some("7d".to_string())).unwrap();
        config
            .set("exclude-newer.cutoff", Some("14d".to_string()))
            .unwrap();
        assert_eq!(
            config.exclude_newer,
            Some(ExcludeNewerConfig::from_cutoff("14d".parse().unwrap()))
        );

        config.set("exclude-newer", None).unwrap();
        assert_eq!(config.exclude_newer, None);
    }

    #[test]
    fn test_edit_exclude_newer_exemption_names_are_normalized() {
        use rattler_conda_types::{NamelessMatchSpec, ParseStrictness};

        let mut config = TestConfig::default();
        config
            .set(
                "exclude-newer",
                Some(
                    r#"{"cutoff": "7d", "exemptions": {"ruff": {"version": "*", "build": "py*"}}}"#
                        .to_string(),
                ),
            )
            .unwrap();

        // A field of an exemption that is written in a different case keeps
        // the other fields, under the name as it is edited.
        config
            .set(
                "exclude-newer.exemptions.Ruff.version",
                Some("==1".to_string()),
            )
            .unwrap();
        let exemptions = &config.exclude_newer.as_ref().unwrap().exemptions;
        assert_eq!(exemptions.len(), 1);
        let (name, exemption) = exemptions.first().unwrap();
        assert_eq!(name.as_source(), "Ruff");
        assert_eq!(
            exemption.spec,
            NamelessMatchSpec::from_str("==1 py*", ParseStrictness::Lenient).unwrap()
        );

        // Setting an exemption replaces it.
        config
            .set("exclude-newer.exemptions.RUFF", Some("*".to_string()))
            .unwrap();
        let exemptions = &config.exclude_newer.as_ref().unwrap().exemptions;
        assert_eq!(exemptions.len(), 1);
        assert_eq!(exemptions.first().unwrap().0.as_source(), "RUFF");

        // Unsetting it removes it, and the cutoff is left on its own.
        config.set("exclude-newer.exemptions.ruff", None).unwrap();
        assert_eq!(
            config.exclude_newer,
            Some(
                crate::config::exclude_newer::ExcludeNewerConfig::from_cutoff(
                    "7d".parse().unwrap()
                )
            )
        );
    }

    #[test]
    fn test_edit_exclude_newer_exemption_field_keeps_version() {
        use rattler_conda_types::{NamelessMatchSpec, PackageName, ParseStrictness};

        let mut config = TestConfig::default();
        config
            .set(
                "exclude-newer",
                Some(r#"{"cutoff": "7d", "exemptions": {"ruff": ">=0.5,<0.6"}}"#.to_string()),
            )
            .unwrap();

        // Editing a field of an exemption that is written as a version keeps
        // the version.
        config
            .set(
                "exclude-newer.exemptions.ruff.build",
                Some("py*".to_string()),
            )
            .unwrap();
        let exemption =
            &config.exclude_newer.as_ref().unwrap().exemptions[&PackageName::new_unchecked("ruff")];
        assert_eq!(
            exemption.spec,
            NamelessMatchSpec::from_str(">=0.5,<0.6 py*", ParseStrictness::Lenient).unwrap()
        );

        config
            .set("exclude-newer.exemptions.ruff", Some(">=1".to_string()))
            .unwrap();
        config
            .set(
                "exclude-newer.exemptions.ruff.cutoff",
                Some("2026-10-12".to_string()),
            )
            .unwrap();
        let exemption =
            &config.exclude_newer.as_ref().unwrap().exemptions[&PackageName::new_unchecked("ruff")];
        assert_eq!(
            exemption.spec,
            NamelessMatchSpec::from_str(">=1", ParseStrictness::Lenient).unwrap()
        );
        assert_eq!(
            exemption
                .cutoff
                .as_ref()
                .map(crate::config::exclude_newer::ExcludeNewerCutoff::as_str),
            Some("2026-10-12")
        );
    }

    #[test]
    fn test_edit_exclude_newer_reports_error_of_string_value() {
        let mut config = TestConfig::default();
        config.set("exclude-newer", Some("7d".to_string())).unwrap();

        // `2026` parses as a number, but the error is about the cutoff it
        // is as a string.
        let error = config
            .set("exclude-newer", Some("2026".to_string()))
            .unwrap_err();
        assert!(
            error.to_string().contains("invalid cutoff `2026`"),
            "{error}"
        );

        // A field that doesn't take a string reports the error of the
        // number.
        let error = config
            .set("concurrency.solves", Some("1.5".to_string()))
            .unwrap_err();
        assert!(
            error.to_string().contains("invalid type: floating point"),
            "{error}"
        );
    }

    #[test]
    fn test_edit_exclude_newer_rejects_invalid_values() {
        let mut config = TestConfig::default();
        config.set("exclude-newer", Some("7d".to_string())).unwrap();

        for (key, value) in [
            ("exclude-newer", "7 weeks ago"),
            ("exclude-newer.cutoff", "yesterday"),
            ("exclude-newer.exemptions.ruff", ">>>"),
            ("exclude-newer.exemptions.ruff.bogus", "*"),
            ("exclude-newer.exemptions.ruff.cutoff", "7d"),
            (
                "exclude-newer",
                r#"{"cutoff": "7d", "exemptions": {"ruff": {}}}"#,
            ),
            ("exclude-newer", r#"{"cutoff": "7d", "bogus": 1}"#),
        ] {
            let error = config.set(key, Some(value.to_string())).unwrap_err();
            assert!(
                matches!(error, crate::edit::ConfigEditError::InvalidValue { .. }),
                "{key} = {value}: {error}"
            );
        }

        assert_eq!(
            config.exclude_newer,
            Some(
                crate::config::exclude_newer::ExcludeNewerConfig::from_cutoff(
                    "7d".parse().unwrap()
                )
            )
        );
    }

    #[test]
    fn test_edit_exclude_newer_exemption_requires_cutoff() {
        let mut config = TestConfig::default();
        for key in [
            "exclude-newer.exemptions.ruff",
            "exclude-newer.exemptions.ruff.version",
        ] {
            let error = config.set(key, Some("*".to_string())).unwrap_err();
            assert!(
                error.to_string().contains(
                    "`exclude-newer` is not set, set its cutoff before adding exemptions"
                ),
                "{key}: {error}"
            );
        }
        let error = config
            .set(
                "exclude-newer.exemptions",
                Some(r#"{"ruff": "*"}"#.to_string()),
            )
            .unwrap_err();
        assert!(
            error.to_string().contains("`exclude-newer` is not set"),
            "{error}"
        );
        assert_eq!(config.exclude_newer, None);

        // Unsetting an exemption that is not set is fine.
        config.set("exclude-newer.exemptions.ruff", None).unwrap();
    }

    #[test]
    fn test_unknown_exclude_newer_key_is_rejected() {
        let error = TestConfig::from_toml_str(
            r#"
            [exclude-newer]
            cutoff = "7d"
            exemption = { ruff = "*" }
            "#,
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("unknown field `exemption`"),
            "{error}"
        );
    }

    #[test]
    fn test_merge_exclude_newer() {
        let (config1, _) = TestConfig::from_toml_str(r#"exclude-newer = "7d""#).unwrap();
        let (config2, _) = TestConfig::from_toml_str(
            r#"
            [exclude-newer]
            cutoff = "1d"
            exemptions = { ruff = "*" }
            "#,
        )
        .unwrap();

        // The value is replaced as a whole, not merged.
        let merged = config1.clone().merge_config(&config2).unwrap();
        assert_eq!(merged.exclude_newer, config2.exclude_newer);
        let merged = config2.merge_config(&config1).unwrap();
        assert_eq!(merged.exclude_newer, config1.exclude_newer);
        let merged = config1
            .clone()
            .merge_config(&TestConfig::default())
            .unwrap();
        assert_eq!(merged.exclude_newer, config1.exclude_newer);
    }

    #[test]
    fn test_save_and_load_config() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("config.toml");

        let mut config = TestConfig::default();
        config
            .set(
                "default-channels",
                Some(r#"["conda-forge", "bioconda"]"#.to_string()),
            )
            .unwrap();
        config
            .set("tls-no-verify", Some("true".to_string()))
            .unwrap();
        config
            .set("concurrency.solves", Some("8".to_string()))
            .unwrap();

        // Save the config
        config.save(&config_path).unwrap();

        // Verify file was created and can be read
        assert!(config_path.exists());
        let content = std::fs::read_to_string(&config_path).unwrap();
        assert!(content.contains("default_channels") || content.contains("default-channels"));
        assert!(content.contains("tls_no_verify") || content.contains("tls-no-verify"));
        assert!(content.contains("[concurrency]"));

        // Load config from file
        let loaded_config = TestConfig::load_from_files([&config_path]).unwrap();
        assert_eq!(
            loaded_config
                .default_channels
                .as_ref()
                .map(std::vec::Vec::len),
            Some(2)
        );
        assert_eq!(loaded_config.tls_no_verify, Some(true));
        assert_eq!(loaded_config.concurrency.solves, 8);
        assert_eq!(loaded_config.loaded_from, vec![config_path]);
    }

    #[test]
    fn test_config_edit_and_save_snapshot() {
        let mut config = TestConfig::default();

        // Edit multiple configuration values
        config
            .set(
                "default-channels",
                Some(r#"["conda-forge", "bioconda", "pytorch"]"#.to_string()),
            )
            .unwrap();
        config
            .set("tls-no-verify", Some("true".to_string()))
            .unwrap();
        config
            .set("concurrency.solves", Some("12".to_string()))
            .unwrap();
        config
            .set("concurrency.downloads", Some("24".to_string()))
            .unwrap();
        config
            .set(
                "authentication-override-file",
                Some("/home/user/.rattler-auth".to_string()),
            )
            .unwrap();
        config
            .set(
                "mirrors",
                Some(r#"{"https://conda.anaconda.org": ["https://mirror1.com", "https://mirror2.com"]}"#.to_string()),
            )
            .unwrap();

        // Use the config's to_toml() method for consistent serialization
        let toml_output = config.to_toml().unwrap();
        insta::assert_snapshot!("basic_config_edit", toml_output);
    }

    #[test]
    fn test_proxy_config_edit_snapshot() {
        let mut config = TestConfig::default();

        // Edit proxy configuration
        config
            .set(
                "proxy-config.https",
                Some("https://corporate-proxy.example.com:8080".to_string()),
            )
            .unwrap();
        config
            .set(
                "proxy-config.http",
                Some("http://corporate-proxy.example.com:8080".to_string()),
            )
            .unwrap();
        config
            .set(
                "proxy-config.non-proxy-hosts",
                Some(r#"["localhost", "127.0.0.1", "*.internal.com"]"#.to_string()),
            )
            .unwrap();

        // Use the config's to_toml() method for consistent serialization
        let toml_output = config.to_toml().unwrap();
        insta::assert_snapshot!("proxy_config_edit", toml_output);
    }

    #[test]
    fn test_repodata_config_edit_snapshot() {
        let mut config = TestConfig::default();

        // Edit repodata configuration
        config
            .set("repodata-config.disable-bzip2", Some("false".to_string()))
            .unwrap();
        config
            .set("repodata-config.disable-zstd", Some("true".to_string()))
            .unwrap();
        config
            .set("repodata-config.disable-sharded", Some("false".to_string()))
            .unwrap();

        // Use the config's to_toml() method for consistent serialization
        let toml_output = config.to_toml().unwrap();
        insta::assert_snapshot!("repodata_config_edit", toml_output);
    }

    #[test]
    fn test_s3_config_edit_snapshot() {
        let mut config = TestConfig::default();

        // Add S3 bucket configurations
        config
            .set(
                "s3-options.production-bucket",
                Some(r#"{"endpoint-url": "https://s3.us-east-1.amazonaws.com", "region": "us-east-1", "addressing-style": "virtual-host"}"#.to_string()),
            )
            .unwrap();
        config
            .set(
                "s3-options.dev-bucket",
                Some(r#"{"endpoint-url": "https://minio.dev.example.com", "region": "us-west-2", "addressing-style": "path"}"#.to_string()),
            )
            .unwrap();

        // Edit individual S3 bucket properties
        config
            .set(
                "s3-options.production-bucket.region",
                Some("us-west-1".to_string()),
            )
            .unwrap();

        // Use the config's to_toml() method for consistent serialization
        let toml_output = config.to_toml().unwrap();
        insta::assert_snapshot!("s3_config_edit", toml_output);
    }

    #[test]
    fn test_comprehensive_config_edit_snapshot() {
        let mut config = TestConfig::default();

        // Edit comprehensive configuration covering all areas
        config
            .set(
                "default-channels",
                Some(r#"["conda-forge", "bioconda", "nvidia", "pytorch"]"#.to_string()),
            )
            .unwrap();
        config
            .set("tls-no-verify", Some("false".to_string()))
            .unwrap();
        config
            .set(
                "authentication-override-file",
                Some("/etc/conda/auth.json".to_string()),
            )
            .unwrap();
        config
            .set("concurrency.solves", Some("16".to_string()))
            .unwrap();
        config
            .set("concurrency.downloads", Some("32".to_string()))
            .unwrap();
        config
            .set(
                "mirrors",
                Some(r#"{
                    "https://conda.anaconda.org": ["https://mirror.example.com", "https://backup.example.com"],
                    "https://repo.continuum.io": ["https://fast-mirror.net"]
                }"#.to_string()),
            )
            .unwrap();
        config
            .set(
                "proxy-config.https",
                Some("https://secure-proxy.company.com:443".to_string()),
            )
            .unwrap();
        config
            .set(
                "proxy-config.non-proxy-hosts",
                Some(r#"["localhost", "*.company.com", "10.0.0.0/8"]"#.to_string()),
            )
            .unwrap();
        config
            .set("repodata-config.disable-zstd", Some("false".to_string()))
            .unwrap();
        config
            .set(
                "s3-options.company-bucket",
                Some(r#"{"endpoint-url": "https://s3.company.com", "region": "company-region", "addressing-style": "path"}"#.to_string()),
            )
            .unwrap();
        config
            .set("run-post-link-scripts", Some("insecure".to_string()))
            .unwrap();

        // Use the config's to_toml() method for consistent serialization
        let toml_output = config.to_toml().unwrap();
        insta::assert_snapshot!("comprehensive_config_edit", toml_output);
    }

    #[test]
    fn test_config_save_and_load_roundtrip_snapshot() {
        let temp_dir = TempDir::new().unwrap();
        let config_path = temp_dir.path().join("roundtrip.toml");

        let mut original_config = TestConfig::default();

        // Configure a complex setup
        original_config
            .set(
                "default-channels",
                Some(r#"["conda-forge", "pytorch", "nvidia"]"#.to_string()),
            )
            .unwrap();
        original_config
            .set("concurrency.solves", Some("6".to_string()))
            .unwrap();
        original_config
            .set(
                "s3-options.test-bucket",
                Some(r#"{"endpoint-url": "https://s3.amazonaws.com", "region": "us-east-1", "addressing-style": "virtual-host"}"#.to_string()),
            )
            .unwrap();

        // Save the config using the save() method
        original_config.save(&config_path).unwrap();

        // Read the saved TOML content
        let saved_content = std::fs::read_to_string(&config_path).unwrap();
        insta::assert_snapshot!("config_save_roundtrip", saved_content);

        // Verify roundtrip consistency by loading and comparing
        let loaded_config = TestConfig::load_from_files([&config_path]).unwrap();
        assert_eq!(
            loaded_config
                .default_channels
                .as_ref()
                .map(std::vec::Vec::len),
            Some(3)
        );
        assert_eq!(loaded_config.concurrency.solves, 6);
        assert!(loaded_config.s3_options.0.contains_key("test-bucket"));
    }

    #[test]
    fn test_config_error_handling() {
        let mut config = TestConfig::default();

        // Test unknown key error
        let result = config.set("unknown-key", Some("value".to_string()));
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            crate::edit::ConfigEditError::UnknownKey { .. }
        ));

        // Unsetting an unknown key is also rejected
        let result = config.set("unknown-key", None);
        assert!(matches!(
            result.unwrap_err(),
            crate::edit::ConfigEditError::UnknownKey { .. }
        ));

        // Test invalid value for mirrors (a map is required)
        let result = config.set("mirrors", Some("invalid json".to_string()));
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            crate::edit::ConfigEditError::InvalidValue { .. }
        ));

        // Test invalid boolean
        let result = config.set("tls-no-verify", Some("not-a-boolean".to_string()));
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            crate::edit::ConfigEditError::InvalidValue { .. }
        ));

        // Test invalid TLS root certificate selection
        let result = config.set("tls-root-certs", Some("not-a-store".to_string()));
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            crate::edit::ConfigEditError::InvalidValue { .. }
        ));

        // Test invalid number
        let result = config.set("concurrency.solves", Some("not-a-number".to_string()));
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            crate::edit::ConfigEditError::InvalidValue { .. }
        ));

        // Test invalid URL
        let result = config.set("proxy-config.https", Some("not-a-url".to_string()));
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            crate::edit::ConfigEditError::InvalidValue { .. }
        ));
    }

    #[test]
    fn test_config_keys_listing() {
        let config = TestConfig::default();
        let keys = config.keys();

        // Verify that all expected key categories are present
        assert!(keys.iter().any(|k| k.starts_with("build.")));
        assert!(keys.iter().any(|k| k.starts_with("repodata-config.")));
        assert!(keys.iter().any(|k| k.starts_with("concurrency.")));
        assert!(keys.iter().any(|k| k.starts_with("proxy-config.")));

        // Extension keys are listed as well
        assert!(keys.contains(&"custom_field".to_string()));

        // Verify core keys are present
        assert!(keys.contains(&"default-channels".to_string()));
        assert!(keys.contains(&"authentication-override-file".to_string()));
        assert!(keys.contains(&"tls-no-verify".to_string()));
        assert!(keys.contains(&"tls-root-certs".to_string()));
        assert!(keys.contains(&"mirrors".to_string()));
        assert!(keys.contains(&"multichannels".to_string()));
    }

    #[test]
    fn test_merge_multiple_configs() {
        let base_config = TestConfig {
            common: CommonConfig {
                default_channels: Some(vec!["defaults".parse().unwrap()]),
                tls_no_verify: Some(false),
                ..Default::default()
            },
            ..Default::default()
        };

        let user_config = TestConfig {
            common: CommonConfig {
                default_channels: Some(vec!["conda-forge".parse().unwrap()]),
                authentication_override_file: Some(PathBuf::from("/home/user/.conda-auth")),
                ..Default::default()
            },
            extensions: TestExtension {
                custom_field: Some("user-value".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };

        let project_config = TestConfig {
            common: CommonConfig {
                concurrency: crate::config::concurrency::ConcurrencyConfig {
                    solves: 4,
                    downloads: 8,
                },
                ..Default::default()
            },
            extensions: TestExtension {
                numeric_field: Some(50),
                bool_field: Some(true),
                ..Default::default()
            },
            ..Default::default()
        };

        // Merge configs in order: base -> user -> project
        let merged = base_config
            .merge_config(&user_config)
            .unwrap()
            .merge_config(&project_config)
            .unwrap();

        // Project config takes priority for overlapping fields
        assert_eq!(merged.concurrency.solves, 4);
        assert_eq!(merged.concurrency.downloads, 8);

        // User config values are preserved where not overridden
        assert_eq!(
            merged.default_channels.as_ref().map(std::vec::Vec::len),
            Some(1)
        );
        assert_eq!(
            merged.authentication_override_file,
            Some(PathBuf::from("/home/user/.conda-auth"))
        );

        // Base config values are preserved where not overridden
        assert_eq!(merged.tls_no_verify, Some(false));

        // Extension values are merged properly
        assert_eq!(
            merged.extensions.custom_field,
            Some("user-value".to_string())
        );
        assert_eq!(merged.extensions.numeric_field, Some(50));
        assert_eq!(merged.extensions.bool_field, Some(true));
    }

    // Load config file from `test-data` directory
    fn load_test_config() -> TestConfig {
        let config_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("test-data")
            .join("config.toml");
        TestConfig::load_from_files([&config_path]).expect("Failed to load test config")
    }

    #[test]
    fn test_load_and_validate_test_config() {
        let config = load_test_config();
        assert_eq!(
            config.default_channels,
            Some(vec!["conda-forge".parse().unwrap()])
        );
        assert_eq!(config.tls_no_verify, Some(false));
        assert_eq!(
            config.authentication_override_file,
            Some("/path/to/your/override.json".into())
        );
        assert_eq!(config.mirrors.len(), 2);
        assert!(config.s3_options.0.contains_key("my-bucket"));

        assert_eq!(
            config.build.package_format,
            Some(PackageFormatAndCompression {
                archive_type: rattler_conda_types::package::CondaArchiveType::TarBz2,
                compression_level:
                    rattler_conda_types::compression_level::CompressionLevel::Numeric(3)
            })
        );

        // The following config is _NOT LOADED_ from test data, so we are just checking if it has the default values
        assert_ne!(
            config.channel_config.root_dir,
            PathBuf::from("/path/to/your/channels")
        );
        assert_ne!(
            *config.channel_config.channel_alias,
            Url::parse("https://friendly.conda.server").unwrap()
        );
    }
}
