use std::{
    fmt::{Display, Formatter},
    path::{Path, PathBuf},
    str::FromStr,
};

use file_url::directory_path_to_url;
use rattler_redaction::Redact;
use serde::{Deserialize, Serialize, Serializer};
use thiserror::Error;
use typed_path::{Utf8TypedPath, Utf8TypedPathBuf};
use url::Url;

use super::{ParseSubdirError, Subdir};
use crate::utils::{UrlWithTrailingSlash, path::is_path, url::parse_scheme};

mod channel_url;
mod multi_channel;

pub use channel_url::ChannelUrl;
pub use multi_channel::{
    ChannelOrMultiChannel, ChannelSpecifier, MultiChannel, MultiChannelError, MultiChannels,
    ParseChannelSpecifierError,
};

const DEFAULT_CHANNEL_ALIAS: &str = "https://conda.anaconda.org";

/// The `ChannelConfig` describes properties that are required to resolve
/// "simple" channel names to channel URLs.
///
/// When working with [`Channel`]s you want to resolve them to a Url. The Url
/// describes where to find the data in the channel. Working with URLs is less
/// user friendly since most of the time users only use channels from one
/// particular server. Conda solves this by allowing users not to specify a full
/// Url but instead only specify the name of the channel and reading the primary
/// server address from a configuration file (e.g. `.condarc`).
#[derive(Debug, Clone, Serialize, Deserialize, Hash, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub struct ChannelConfig {
    /// A url to prefix to channel names that don't start with a Url. Usually
    /// this Url refers to the `https://conda.anaconda.org` server but users are free to change this. This allows
    /// naming channels just by their name instead of their entire Url (e.g.
    /// "conda-forge" actually refers to `<https://conda.anaconda.org/conda-forge>`).
    ///
    /// The url always ends with a `/`, so channel names are appended to its
    /// full path.
    ///
    /// The default value is: <https://conda.anaconda.org>
    #[serde(alias = "channel_alias")] // Continue supporting snake_case alias
    pub channel_alias: UrlWithTrailingSlash,

    /// For local channels, the root directory from which to resolve relative
    /// paths. Most of the time you would initialize this with the current
    /// working directory.
    #[serde(alias = "root_dir")] // Continue supporting snake_case alias
    pub root_dir: PathBuf,
}

impl ChannelConfig {
    /// Create a new `ChannelConfig` with the default values.
    pub fn default_with_root_dir(root_dir: PathBuf) -> Self {
        Self {
            root_dir,
            channel_alias: UrlWithTrailingSlash::from_str(DEFAULT_CHANNEL_ALIAS)
                .expect("could not parse default channel alias"),
        }
    }
    /// Strip the channel alias if the base url is "under" the channel alias.
    /// This returns the name of the channel (for example "conda-forge" for
    /// `https://conda.anaconda.org/conda-forge` when the channel alias is
    /// `https://conda.anaconda.org`).
    pub fn strip_channel_alias(&self, base_url: &Url) -> Option<String> {
        base_url
            .as_str()
            .strip_prefix(self.channel_alias.as_str())
            .map(|s| s.trim_matches('/').to_string())
            .filter(|s| !s.is_empty())
    }

    /// Returns the url of the channel with the given name under the channel
    /// alias. Each `/`- or `\`-separated part of the name becomes one path
    /// segment, so the name can never change the host or escape the alias.
    pub(crate) fn channel_url_for_name(&self, name: &str) -> ChannelUrl {
        let mut url = Url::from(self.channel_alias.clone());
        if let Ok(mut segments) = url.path_segments_mut() {
            // The alias ends with `/`, which leaves an empty last segment.
            segments.pop_if_empty();
            segments.extend(name.split(['/', '\\']));
        }
        url.into()
    }

    /// Returns the canonical name of a channel with the given base url.
    pub fn canonical_name(&self, base_url: &Url) -> String {
        if let Some(stripped) = self.strip_channel_alias(base_url) {
            stripped
        } else {
            base_url.clone().redact().to_string()
        }
    }
}

/// Represents a channel description as either a name (e.g. `conda-forge`) or a
/// base url.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum NamedChannelOrUrl {
    /// A named channel
    Name(String),

    /// A url
    Url(Url),

    /// A path. Can either be absolute or relative.
    Path(Utf8TypedPathBuf),
}

impl NamedChannelOrUrl {
    /// Returns a normalized copy of this [`NamedChannelOrUrl`].
    ///
    /// For [`NamedChannelOrUrl::Url`], this strips any trailing `/` from the
    /// URL's path while preserving the query and fragment, so that URLs
    /// differing only by a trailing slash compare equal under `Eq` and `Hash`.
    pub fn normalized(&self) -> Self {
        match self {
            NamedChannelOrUrl::Url(url) => {
                let mut url = url.clone();
                let path = url.path().trim_end_matches('/').to_string();
                url.set_path(&path);
                NamedChannelOrUrl::Url(url)
            }
            NamedChannelOrUrl::Name(_) | NamedChannelOrUrl::Path(_) => self.clone(),
        }
    }

    /// Returns the string representation of the channel.
    ///
    /// This method ensures that if the channel is a url, it does not end with a
    /// `/`.
    pub fn as_str(&self) -> &str {
        match self {
            NamedChannelOrUrl::Name(name) => name,
            NamedChannelOrUrl::Url(url) => url.as_str().trim_end_matches('/'),
            NamedChannelOrUrl::Path(path) => path.as_str(),
        }
    }

    /// Converts the channel to a base url using the given configuration.
    /// This method ensures that the base url always ends with a `/`.
    pub fn into_base_url(self, config: &ChannelConfig) -> Result<ChannelUrl, ParseChannelError> {
        let url = match self {
            NamedChannelOrUrl::Name(name) => config.channel_url_for_name(&name),
            NamedChannelOrUrl::Url(url) => url.into(),
            NamedChannelOrUrl::Path(path) => {
                let absolute_path = absolute_path(path.as_str(), &config.root_dir)?;
                directory_path_to_url(absolute_path.to_path())
                    .map_err(|_err| ParseChannelError::InvalidPath(path.to_string()))?
                    .into()
            }
        };
        Ok(url)
    }

    /// Converts this instance into a channel.
    pub fn into_channel(self, config: &ChannelConfig) -> Result<Channel, ParseChannelError> {
        let name = match &self {
            NamedChannelOrUrl::Name(name) => Some(name.clone()),
            NamedChannelOrUrl::Url(base_url) => config.strip_channel_alias(base_url),
            NamedChannelOrUrl::Path(_) => None,
        };
        let base_url = self.into_base_url(config)?;
        Ok(Channel {
            name,
            base_url,
            platforms: None,
        })
    }
}

impl Display for NamedChannelOrUrl {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            NamedChannelOrUrl::Url(_) => write!(f, "{}", self.normalized().as_str()),
            _ => write!(f, "{}", self.as_str()),
        }
    }
}

impl FromStr for NamedChannelOrUrl {
    type Err = url::ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if parse_scheme(s).is_some() {
            Ok(NamedChannelOrUrl::Url(Url::from_str(s)?))
        } else if is_path(s) {
            Ok(NamedChannelOrUrl::Path(s.into()))
        } else {
            Ok(NamedChannelOrUrl::Name(s.to_string()))
        }
    }
}

impl<'de> serde::Deserialize<'de> for NamedChannelOrUrl {
    fn deserialize<D>(deserializer: D) -> Result<NamedChannelOrUrl, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        NamedChannelOrUrl::from_str(&s).map_err(serde::de::Error::custom)
    }
}

impl serde::Serialize for NamedChannelOrUrl {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.as_str().serialize(serializer)
    }
}

/// `Channel`s are the primary source of package information.
#[derive(Debug, Clone, Serialize, Eq, PartialEq, Hash, Deserialize)]
pub struct Channel {
    /// The platforms supported by this channel, or None if no explicit
    /// platforms have been specified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platforms: Option<Vec<Subdir>>,

    /// Base URL of the channel, everything is relative to this url.
    pub base_url: ChannelUrl,

    /// The name of the channel
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Channel {
    /// Parses a [`Channel`] from a string and a channel configuration.
    pub fn from_str(
        str: impl AsRef<str>,
        config: &ChannelConfig,
    ) -> Result<Self, ParseChannelError> {
        let str = str.as_ref();
        let (platforms, channel) = parse_platforms(str)?;

        let channel = if parse_scheme(channel).is_some() {
            let url = Url::parse(channel)?;
            let name = config.strip_channel_alias(&url);
            let base_channel = Channel::from_url(url);

            Channel {
                name: name.or(base_channel.name),
                platforms,
                ..base_channel
            }
        } else if is_path(channel) {
            #[cfg(target_arch = "wasm32")]
            return Err(ParseChannelError::InvalidPath(channel.to_string()));

            #[cfg(not(target_arch = "wasm32"))]
            {
                let absolute_path = absolute_path(channel, &config.root_dir)?;
                let url = directory_path_to_url(absolute_path.to_path())
                    .map_err(|_err| ParseChannelError::InvalidPath(channel.to_owned()))?;
                Self {
                    platforms,
                    base_url: url.into(),
                    name: Some(channel.to_owned()),
                }
            }
        } else {
            // Validate that the channel is a valid name. Brackets are
            // rejected so a malformed platform selector (`name[linux-64]x`)
            // errors instead of becoming a literal channel name.
            if channel.contains([':', '\\', '[', ']']) {
                return Err(ParseChannelError::InvalidName(channel.to_owned()));
            }
            Channel {
                platforms,
                ..Channel::from_name(channel, config)
            }
        };

        Ok(channel)
    }

    /// Set the explicit platforms of the channel.
    pub fn with_explicit_platforms(self, platforms: impl IntoIterator<Item = Subdir>) -> Self {
        Self {
            platforms: Some(platforms.into_iter().collect()),
            ..self
        }
    }

    /// Constructs a new [`Channel`] from a `Url` and associated platforms.
    pub fn from_url(url: impl Into<ChannelUrl>) -> Self {
        // Get the path part of the URL but trim the directory suffix
        let url: ChannelUrl = url.into();

        let path = url.url().path().trim_end_matches('/');

        // Case 1: No path give, channel name is ""

        // Case 2: migrated_custom_channels
        // Case 3: migrated_channel_aliases
        // Case 4: custom_channels matches
        // Case 5: channel_alias match

        if url.url().has_host() {
            // Case 7: Fallback
            let name = path.trim_start_matches('/');
            Self {
                platforms: None,
                name: (!name.is_empty()).then_some(name).map(str::to_owned),
                base_url: url,
            }
        } else {
            // Case 6: non-otherwise-specified file://-type urls
            let name = path
                .rsplit_once('/')
                .map_or_else(|| path, |(_, path_part)| path_part);
            Self {
                platforms: None,
                name: (!name.is_empty()).then_some(name).map(str::to_owned),
                base_url: url,
            }
        }
    }

    /// Construct a channel from a name, platform and configuration.
    pub fn from_name(name: &str, config: &ChannelConfig) -> Self {
        // TODO: custom channels

        let name = name.trim_end_matches('/');
        Self {
            platforms: None,
            base_url: config.channel_url_for_name(name),
            name: (!name.is_empty()).then_some(name).map(str::to_owned),
        }
    }

    /// Constructs a channel from a directory path.
    ///
    /// A relative path is canonicalized, so it must point to an existing
    /// directory. Use [`Channel::try_from_directory`] for a variant that
    /// returns an error instead of panicking.
    ///
    /// # Panics
    ///
    /// Panics if the path is not an absolute path or could not be
    /// canonicalized.
    #[cfg(not(target_arch = "wasm32"))]
    #[deprecated(
        since = "0.47.3",
        note = "this function panics on invalid paths; use `Channel::try_from_directory` instead"
    )]
    pub fn from_directory(path: &Path) -> Self {
        Self::try_from_directory(path).expect("could not create channel from directory")
    }

    /// Constructs a channel from a directory path.
    ///
    /// This is the non-panicking variant of [`Channel::from_directory`]. A
    /// relative path is canonicalized, so it must point to an existing
    /// directory; otherwise a [`ParseChannelError::InvalidPath`] is returned.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn try_from_directory(path: &Path) -> Result<Self, ParseChannelError> {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            path.canonicalize().map_err(|err| {
                ParseChannelError::InvalidPath(format!("{}: {err}", path.display()))
            })?
        };

        let url = Url::from_directory_path(&path)
            .map_err(|()| ParseChannelError::InvalidPath(path.display().to_string()))?;
        Ok(Self {
            platforms: None,
            base_url: url.into(),
            name: None,
        })
    }

    /// Returns the name of the channel
    pub fn name(&self) -> &str {
        match self.base_url.url().scheme() {
            // The name of the channel is only defined for http and https channels.
            // If the name is not defined we return the base url.
            "https" | "http" => self
                .name
                .as_deref()
                .unwrap_or_else(|| self.base_url.as_str()),
            _ => self.base_url.as_str(),
        }
    }

    /// Returns the Urls for the given platform
    pub fn platform_url(&self, platform: Subdir) -> Url {
        self.base_url.platform_url(platform)
    }

    /// Returns the Urls for all the supported platforms of this package.
    pub fn platforms_url(&self) -> Vec<(Subdir, Url)> {
        self.platforms_or_default()
            .iter()
            .map(|&platform| (platform, self.platform_url(platform)))
            .collect()
    }

    /// Returns the platforms explicitly mentioned in the channel or the default
    /// platforms of the current system.
    pub fn platforms_or_default(&self) -> &[Subdir] {
        if let Some(platforms) = &self.platforms {
            platforms.as_slice()
        } else {
            default_platforms()
        }
    }

    /// Returns the canonical name of the channel
    pub fn canonical_name(&self) -> String {
        self.base_url.url().clone().redact().to_string()
    }
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
/// Error that can occur when parsing a channel.
pub enum ParseChannelError {
    /// Error when the platform could not be parsed.
    #[error("could not parse the platforms")]
    ParseSubdirError(#[source] ParseSubdirError),

    /// Error when the url could not be parsed.
    #[error("could not parse url")]
    ParseUrlError(#[source] url::ParseError),

    /// Error when the path is invalid.
    #[error("invalid path '{0}'")]
    InvalidPath(String),

    /// Error when the channel name is invalid.
    #[error("invalid channel name: '{0}'")]
    InvalidName(String),

    /// The root directory is not an absolute path
    #[error("root directory: '{0}' from channel config is not an absolute path")]
    NonAbsoluteRootDir(PathBuf),

    /// The root directory is not UTF-8 encoded.
    #[error("root directory: '{0}' of channel config is not utf8 encoded")]
    NotUtf8RootDir(PathBuf),
}

impl From<ParseSubdirError> for ParseChannelError {
    fn from(err: ParseSubdirError) -> Self {
        ParseChannelError::ParseSubdirError(err)
    }
}

impl From<url::ParseError> for ParseChannelError {
    fn from(err: url::ParseError) -> Self {
        ParseChannelError::ParseUrlError(err)
    }
}

/// Extract the platforms from the given human readable channel.
#[allow(clippy::type_complexity)]
fn parse_platforms(channel: &str) -> Result<(Option<Vec<Subdir>>, &str), ParseSubdirError> {
    // A platform selector is the last `[...]` group, and it must end the
    // string. Using `strip_suffix` avoids panicking on a multi-byte trailing
    // character and misreading a `]` in the middle of the string; `rfind`
    // keeps an IPv6 host bracket (`https://[::1]/x[linux-64]`) out of the
    // selector.
    if let Some(channel_without_suffix) = channel.strip_suffix(']')
        && let Some(start_platform_idx) = channel_without_suffix.rfind('[')
    {
        let platform_part = &channel_without_suffix[start_platform_idx + 1..];
        let platforms = platform_part
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(FromStr::from_str)
            .collect::<Result<Vec<_>, _>>()?;
        let platforms = if platforms.is_empty() {
            None
        } else {
            Some(platforms)
        };
        return Ok((platforms, &channel[0..start_platform_idx]));
    }

    Ok((None, channel))
}

/// Returns the default platforms. These are based on the platform this binary
/// was build for as well as platform agnostic platforms.
pub(crate) const fn default_platforms() -> &'static [Subdir] {
    const DEFAULT_PLATFORMS: &[Subdir] = match Subdir::current() {
        Some(current) => &[current, Subdir::NoArch],
        None => &[Subdir::NoArch],
    };
    DEFAULT_PLATFORMS
}

/// Returns the specified path as an absolute path
fn absolute_path(path_str: &str, root_dir: &Path) -> Result<Utf8TypedPathBuf, ParseChannelError> {
    let path = Utf8TypedPath::from(path_str);
    if path.is_absolute() {
        return Ok(path.normalize());
    }

    // Parse the `~/` as the home folder
    if let Ok(user_path) = path.strip_prefix("~/") {
        return Ok(Utf8TypedPathBuf::from(
            dirs::home_dir()
                .ok_or(ParseChannelError::InvalidPath(path.to_string()))?
                .to_str()
                .ok_or(ParseChannelError::NotUtf8RootDir(PathBuf::from(path_str)))?,
        )
        .join(user_path)
        .normalize());
    }

    let root_dir_str = root_dir
        .to_str()
        .ok_or_else(|| ParseChannelError::NotUtf8RootDir(root_dir.to_path_buf()))?;
    let typed_root_dir = Utf8TypedPath::from(root_dir_str);
    if !typed_root_dir.is_absolute() {
        return Err(ParseChannelError::NonAbsoluteRootDir(
            root_dir.to_path_buf(),
        ));
    }

    Ok(typed_root_dir.join(path).normalize())
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use typed_path::{NativePath, Utf8NativePath};
    use url::Url;

    use super::*;

    #[test]
    fn test_malformed_platform_selector_is_rejected() {
        let config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());
        assert!(matches!(
            Channel::from_str("conda-forge[linux-64]suffix", &config),
            Err(ParseChannelError::InvalidName(_))
        ));
    }

    #[test]
    fn test_ipv6_channel_with_platform_selector() {
        let config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());
        let channel = Channel::from_str("https://[::1]/conda[linux-64,noarch]", &config).unwrap();
        assert_eq!(
            channel.platforms,
            Some(vec![Subdir::Linux64, Subdir::NoArch])
        );
        assert_eq!(channel.base_url.url().as_str(), "https://[::1]/conda/");
    }

    #[test]
    fn test_issue_1953_artifactory_path_parsing() {
        let alias_str = "https://example.jfrog.io/artifactory/api/conda/";
        let config = ChannelConfig {
            channel_alias: Url::from_str(alias_str).unwrap().into(),
            root_dir: std::env::current_dir().unwrap(),
        };

        let full_url = "https://example.jfrog.io/artifactory/api/conda/conda_example";
        let channel = Channel::from_str(full_url, &config).unwrap();

        // Should be "conda_example", not "artifactory/api/conda/conda_example"
        assert_eq!(channel.name.as_deref(), Some("conda_example"));
    }

    #[test]
    fn test_issue_3248_channel_alias_without_trailing_slash() {
        for alias_str in [
            "https://example.jfrog.io/artifactory/api/conda",
            "https://example.jfrog.io/artifactory/api/conda/",
        ] {
            let config = ChannelConfig {
                channel_alias: Url::from_str(alias_str).unwrap().into(),
                root_dir: std::env::current_dir().unwrap(),
            };

            let expected = "https://example.jfrog.io/artifactory/api/conda/conda-forge/";
            let from_str = Channel::from_str("conda-forge", &config).unwrap();
            assert_eq!(from_str.base_url.as_str(), expected);
            let from_name = Channel::from_name("conda-forge", &config);
            assert_eq!(from_name.base_url.as_str(), expected);
            let named = NamedChannelOrUrl::from_str("conda-forge")
                .unwrap()
                .into_channel(&config)
                .unwrap();
            assert_eq!(named.base_url.as_str(), expected);

            // A name cannot replace the host of the alias.
            let channel = Channel::from_name("//evil.example", &config);
            assert_eq!(channel.base_url.url().host_str(), Some("example.jfrog.io"));

            // Only urls below the alias' last path segment are stripped.
            let sibling =
                Url::from_str("https://example.jfrog.io/artifactory/api/condaxyz/conda-forge")
                    .unwrap();
            assert_eq!(config.strip_channel_alias(&sibling), None);
            assert_eq!(
                config.canonical_name(&Url::from_str(expected).unwrap()),
                "conda-forge"
            );
        }
    }

    #[test]
    fn test_parse_platforms() {
        assert_eq!(
            parse_platforms("[noarch, linux-64]"),
            Ok((Some(vec![Subdir::NoArch, Subdir::Linux64]), ""))
        );
        assert_eq!(
            parse_platforms("sometext[noarch]"),
            Ok((Some(vec![Subdir::NoArch]), "sometext"))
        );
        assert_eq!(
            parse_platforms("sometext[noarch,]"),
            Ok((Some(vec![Subdir::NoArch]), "sometext"))
        );
        assert_eq!(parse_platforms("sometext[]"), Ok((None, "sometext")));
        assert!(matches!(
            parse_platforms("[notaplatform]"),
            Err(ParseSubdirError::InvalidName(_))
        ));
        assert!(matches!(
            parse_platforms("[linux-esp32s3]"),
            Err(ParseSubdirError::UnknownSubdir { .. })
        ));
    }

    #[test]
    fn test_absolute_path() {
        let current_dir = std::env::current_dir().expect("no current dir?");
        let native_current_dir =
            Utf8TypedPath::derive(typed_path::utils::utf8_current_dir().expect("").as_str())
                .to_path_buf();
        assert_eq!(
            absolute_path(".", &current_dir).as_ref(),
            Ok(&native_current_dir)
        );
        assert_eq!(
            absolute_path("foo", &current_dir).as_ref(),
            Ok(&native_current_dir.join("foo"))
        );

        let mut parent_dir = native_current_dir.clone();
        assert!(parent_dir.pop());

        assert_eq!(absolute_path("..", &current_dir).as_ref(), Ok(&parent_dir));
        assert_eq!(
            absolute_path("../foo", &current_dir).as_ref(),
            Ok(&parent_dir.join("foo"))
        );

        let home_dir = dirs::home_dir()
            .unwrap()
            .into_os_string()
            .into_encoded_bytes();
        let home_dir = Utf8NativePath::from_bytes_path(NativePath::new(&home_dir))
            .unwrap()
            .to_typed_path();
        assert_eq!(
            absolute_path("~/unix_dir", &current_dir).unwrap(),
            home_dir.join("unix_dir")
        );
        assert_eq!(
            absolute_path("~/unix_dir/test/../test2", &current_dir).unwrap(),
            home_dir.join("unix_dir").join("test2")
        );
    }

    #[test]
    fn test_parse_scheme() {
        assert_eq!(parse_scheme("https://google.com"), Some("https"));
        assert_eq!(parse_scheme("http://google.com"), Some("http"));
        assert_eq!(parse_scheme("google.com"), None);
        assert_eq!(parse_scheme(""), None);
        assert_eq!(parse_scheme("waytoolongscheme://"), None);
        assert_eq!(parse_scheme("1nv4l1d://"), None);
        assert_eq!(parse_scheme("sch3m3://"), Some("sch3m3"));
        assert_eq!(parse_scheme("scheme://"), Some("scheme"));
        assert_eq!(parse_scheme("$ch3m3://"), None);
        assert_eq!(parse_scheme("sch#me://"), None);
    }

    #[test]
    fn parse_by_name() {
        let config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());

        let channel = Channel::from_str("conda-forge", &config).unwrap();
        assert_eq!(
            channel.base_url.url().clone(),
            "https://conda.anaconda.org/conda-forge/".parse().unwrap()
        );
        assert_eq!(channel.name.as_deref(), Some("conda-forge"));
        assert_eq!(channel.name(), "conda-forge");
        assert_eq!(channel.platforms, None);

        assert_eq!(channel, Channel::from_name("conda-forge/", &config));
    }

    #[test]
    fn parse_from_url() {
        let config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());

        let channel =
            Channel::from_str("https://conda.anaconda.org/conda-forge/", &config).unwrap();
        assert_eq!(
            channel.base_url.url().clone(),
            "https://conda.anaconda.org/conda-forge/".parse().unwrap()
        );
        assert_eq!(channel.name.as_deref(), Some("conda-forge"));
        assert_eq!(channel.name(), "conda-forge");
        assert_eq!(channel.platforms, None);
        assert_eq!(
            channel.base_url.to_string(),
            "https://conda.anaconda.org/conda-forge/"
        );

        let channel = Channel::from_str(
            "https://conda.anaconda.org/conda-forge/label/rust_dev",
            &config,
        );
        assert_eq!(channel.unwrap().name(), "conda-forge/label/rust_dev",);
    }

    #[test]
    fn parse_from_file_path() {
        let config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());

        let channel = Channel::from_str("file:///var/channels/conda-forge", &config).unwrap();
        assert_eq!(channel.name.as_deref(), Some("conda-forge"));
        assert_eq!(channel.name(), "file:///var/channels/conda-forge/");
        assert_eq!(
            channel.base_url.url().clone(),
            "file:///var/channels/conda-forge/".parse().unwrap()
        );
        assert_eq!(channel.platforms, None);
        assert_eq!(
            channel.base_url.to_string(),
            "file:///var/channels/conda-forge/"
        );

        let current_dir = std::env::current_dir().expect("no current dir?");
        let channel = Channel::from_str("./dir/does/not_exist", &config).unwrap();
        assert_eq!(channel.name.as_deref(), Some("./dir/does/not_exist"));
        let expected = absolute_path("./dir/does/not_exist", &current_dir).unwrap();
        assert_eq!(
            channel.name(),
            file_url::directory_path_to_url(expected.to_path())
                .unwrap()
                .as_str()
        );
        assert_eq!(channel.platforms, None);
        assert_eq!(
            channel.base_url.url().to_file_path().unwrap(),
            current_dir.join("dir/does/not_exist")
        );
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn try_from_directory() {
        // An existing absolute directory succeeds.
        let current_dir = std::env::current_dir().expect("no current dir?");
        let channel = Channel::try_from_directory(&current_dir).unwrap();
        assert_eq!(channel.base_url.url().to_file_path().unwrap(), current_dir);

        // A relative path to a directory that does not exist cannot be
        // canonicalized and returns an error instead of panicking.
        let missing = Path::new("this/directory/does/not/exist");
        assert!(!missing.is_absolute());
        assert!(matches!(
            Channel::try_from_directory(missing),
            Err(ParseChannelError::InvalidPath(_))
        ));
    }

    #[test]
    fn parse_url_only() {
        let config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());

        let channel = Channel::from_str("http://localhost:1234", &config).unwrap();
        assert_eq!(
            channel.base_url.url().clone(),
            "http://localhost:1234/".parse().unwrap()
        );
        assert_eq!(channel.name, None);
        assert_eq!(channel.platforms, None);
        assert_eq!(channel.name(), "http://localhost:1234/");

        let noarch_url = channel.platform_url(Subdir::NoArch);
        assert_eq!(noarch_url.to_string(), "http://localhost:1234/noarch/");

        assert!(matches!(
            Channel::from_str("http://1000.0000.0001.294", &config),
            Err(ParseChannelError::ParseUrlError(_))
        ));
    }

    #[test]
    fn parse_platform() {
        let platform = Subdir::Linux32;
        let config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());

        let channel = Channel::from_str(
            format!("https://conda.anaconda.org/conda-forge[{platform}]"),
            &config,
        )
        .unwrap();
        assert_eq!(
            channel.base_url.url().clone(),
            "https://conda.anaconda.org/conda-forge/".parse().unwrap()
        );
        assert_eq!(channel.name.as_deref(), Some("conda-forge"));
        assert_eq!(channel.platforms, Some(vec![platform]));

        let channel = Channel::from_str(
            format!("https://conda.anaconda.org/pkgs/main[{platform}]"),
            &config,
        )
        .unwrap();
        assert_eq!(
            channel.base_url.url().clone(),
            "https://conda.anaconda.org/pkgs/main/".parse().unwrap()
        );
        assert_eq!(channel.name.as_deref(), Some("pkgs/main"));
        assert_eq!(channel.platforms, Some(vec![platform]));

        let channel = Channel::from_str("conda-forge/label/rust_dev", &config).unwrap();
        assert_eq!(
            channel.base_url.url().clone(),
            "https://conda.anaconda.org/conda-forge/label/rust_dev/"
                .parse()
                .unwrap()
        );
        assert_eq!(channel.name.as_deref(), Some("conda-forge/label/rust_dev"));
    }

    #[test]
    fn channel_canonical_name() {
        let config = ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap());
        let channel = Channel::from_str("http://localhost:1234", &config).unwrap();

        assert_eq!(channel.canonical_name(), "http://localhost:1234/");

        let channel = Channel::from_str("http://user:password@localhost:1234", &config).unwrap();

        assert_eq!(
            channel.canonical_name(),
            "http://user:********@localhost:1234/"
        );

        let channel =
            Channel::from_str("http://localhost:1234/t/secretfoo/blablub", &config).unwrap();
        assert_eq!(
            channel.canonical_name(),
            "http://localhost:1234/t/********/blablub/"
        );
    }

    #[test]
    fn config_canonical_name() {
        let channel_config = ChannelConfig {
            channel_alias: Url::from_str("https://conda.anaconda.org").unwrap().into(),
            root_dir: std::env::current_dir().expect("No current dir set"),
        };
        assert_eq!(
            channel_config
                .canonical_name(&"https://conda.anaconda.org/conda-forge/".parse().unwrap())
                .as_str(),
            "conda-forge"
        );
        assert_eq!(
            channel_config
                .canonical_name(&Url::from_str("https://prefix.dev/conda-forge/").unwrap())
                .as_str(),
            "https://prefix.dev/conda-forge/"
        );
        assert_eq!(
            channel_config
                .canonical_name(
                    &Url::from_str("https://prefix.dev/t/mysecrettoken/conda-forge/").unwrap()
                )
                .as_str(),
            "https://prefix.dev/t/********/conda-forge/"
        );

        assert_eq!(
            channel_config
                .canonical_name(
                    &Url::from_str("https://user:secret@prefix.dev/conda-forge/").unwrap()
                )
                .as_str(),
            "https://user:********@prefix.dev/conda-forge/"
        );
    }

    #[test]
    fn compare_channel_with_or_without_backslash() {
        let channel_config = ChannelConfig {
            channel_alias: Url::from_str("https://conda.anaconda.org").unwrap().into(),
            root_dir: std::env::current_dir().expect("No current dir set"),
        };

        // Normal channel should have backslash
        let test_channels = vec![
            "conda-forge",
            "conda-forge/",
            "https://conda.anaconda.org/conda-forge",
            "https://conda.anaconda.org/conda-forge/",
            "../conda-forge/",
            "../conda-forge",
        ];

        for channel_str in test_channels {
            let channel = Channel::from_str(channel_str, &channel_config).unwrap();
            assert!(channel.base_url.as_str().ends_with('/'));
            assert!(!channel.base_url.as_str().ends_with("//"));

            let named_channel = NamedChannelOrUrl::from_str(channel_str).unwrap();
            let base_url = named_channel
                .clone()
                .into_base_url(&channel_config)
                .unwrap();
            let base_url_str = base_url.as_str();
            assert!(base_url_str.ends_with('/'));
            assert!(!base_url_str.ends_with("//"));

            let channel = named_channel.into_channel(&channel_config).unwrap();
            assert!(channel.base_url.as_str().ends_with('/'));
            assert!(!channel.base_url.as_str().ends_with("//"));
        }
    }

    #[test]
    fn test_compare_channel_and_named_channel_or_url() {
        let channel_config = ChannelConfig {
            channel_alias: Url::from_str("https://conda.anaconda.org").unwrap().into(),
            root_dir: std::env::current_dir().expect("No current dir set"),
        };
        let named = NamedChannelOrUrl::Name("conda-forge".to_string());
        let channel = Channel::from_str("conda-forge", &channel_config).unwrap();
        assert_eq!(
            &channel.base_url,
            &named.into_channel(&channel_config).unwrap().base_url
        );

        let named = NamedChannelOrUrl::Name("nvidia/label/cuda-11.8.0".to_string());
        let channel = Channel::from_str("nvidia/label/cuda-11.8.0", &channel_config).unwrap();
        assert_eq!(
            channel.base_url,
            named.into_channel(&channel_config).unwrap().base_url
        );
    }

    #[test]
    fn test_named_channel_or_url_normalized() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        fn hash_of<T: Hash>(t: &T) -> u64 {
            let mut s = DefaultHasher::new();
            t.hash(&mut s);
            s.finish()
        }

        let a = NamedChannelOrUrl::from_str("https://repo.example.com/ch/").unwrap();
        let b = NamedChannelOrUrl::from_str("https://repo.example.com/ch").unwrap();
        assert_ne!(a, b);
        assert_eq!(a.normalized(), b.normalized());
        assert_eq!(hash_of(&a.normalized()), hash_of(&b.normalized()));
        assert_eq!(a.to_string(), b.to_string());

        let q_with_slash =
            NamedChannelOrUrl::from_str("https://repo.example.com/ch/?t=1#frag").unwrap();
        let q_no_slash =
            NamedChannelOrUrl::from_str("https://repo.example.com/ch?t=1#frag").unwrap();
        assert_ne!(q_with_slash, q_no_slash);
        assert_eq!(q_with_slash.normalized(), q_no_slash.normalized());
        assert_eq!(
            hash_of(&q_with_slash.normalized()),
            hash_of(&q_no_slash.normalized())
        );
        assert_eq!(
            q_with_slash.to_string(),
            "https://repo.example.com/ch?t=1#frag"
        );
        assert_eq!(q_with_slash.to_string(), q_no_slash.to_string());

        let root_a = NamedChannelOrUrl::from_str("https://repo.example.com/").unwrap();
        let root_b = NamedChannelOrUrl::from_str("https://repo.example.com").unwrap();
        assert_eq!(root_a.normalized(), root_b.normalized());

        let name = NamedChannelOrUrl::from_str("conda-forge").unwrap();
        assert_eq!(name.normalized(), name);

        let path = NamedChannelOrUrl::from_str("./local-channel/").unwrap();
        assert_eq!(path.normalized(), path);
    }
}
