//! Multichannels: named, ordered groups of channels that are requested as a
//! whole, like the `defaults` channel of conda or its
//! `custom_multichannels`.

use std::{
    fmt::{Display, Formatter},
    ops::Index,
    str::FromStr,
};

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{Channel, ChannelConfig, NamedChannelOrUrl, ParseChannelError, parse_platforms};

/// The definitions of multichannels, by name. Each entry lists the channels
/// of the multichannel in order of preference.
///
/// This is the shape of the `multichannels` table of the configuration:
///
/// ```toml
/// [multichannels]
/// defaults = ["https://repo.anaconda.com/pkgs/main", "https://repo.anaconda.com/pkgs/r"]
/// ```
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MultiChannels(IndexMap<String, Vec<NamedChannelOrUrl>>);

impl std::fmt::Debug for MultiChannels {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A named, ordered group of channels that is requested as a whole.
///
/// When solving, the channels of a multichannel share a single channel
/// priority tier and a match spec whose channel is the name of the
/// multichannel (e.g. `defaults::python`) accepts records from every one of
/// them. Records keep referring to the channel they came from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MultiChannel {
    /// The name of the multichannel.
    pub name: String,

    /// The channels of the multichannel, in order of preference.
    pub channels: Vec<Channel>,
}

/// A resolved channel: either a single channel or a multichannel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChannelOrMultiChannel {
    /// A single channel.
    Channel(Channel),

    /// A multichannel.
    MultiChannel(MultiChannel),
}

impl ChannelOrMultiChannel {
    /// Returns the channels this resolves to, in order of preference.
    pub fn channels(&self) -> &[Channel] {
        match self {
            ChannelOrMultiChannel::Channel(channel) => std::slice::from_ref(channel),
            ChannelOrMultiChannel::MultiChannel(multi_channel) => &multi_channel.channels,
        }
    }

    /// Returns the name of the multichannel, or `None` for a single channel.
    pub fn multi_channel_name(&self) -> Option<&str> {
        match self {
            ChannelOrMultiChannel::Channel(_) => None,
            ChannelOrMultiChannel::MultiChannel(multi_channel) => Some(&multi_channel.name),
        }
    }
}

impl From<Channel> for ChannelOrMultiChannel {
    fn from(channel: Channel) -> Self {
        ChannelOrMultiChannel::Channel(channel)
    }
}

impl From<MultiChannel> for ChannelOrMultiChannel {
    fn from(multi_channel: MultiChannel) -> Self {
        ChannelOrMultiChannel::MultiChannel(multi_channel)
    }
}

/// An error that can occur when defining or resolving a multichannel.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MultiChannelError {
    /// The name is not a valid multichannel name, see
    /// [`MultiChannel::is_valid_name`].
    #[error(
        "'{0}' is not a valid multichannel name: it must be non-empty and must not contain '/', '\\', ':', ',', '=', '[', ']' or whitespace"
    )]
    InvalidName(String),

    /// The multichannel does not contain any channels.
    #[error("multichannel '{0}' does not contain any channels")]
    Empty(String),

    /// The multichannel contains another multichannel.
    #[error("multichannel '{name}' cannot contain another multichannel ('{nested}')")]
    Nested {
        /// The name of the multichannel.
        name: String,
        /// The name of the multichannel it contains.
        nested: String,
    },

    /// The multichannel contains the same channel more than once.
    #[error("multichannel '{name}' contains '{channel}' more than once")]
    DuplicateChannel {
        /// The name of the multichannel.
        name: String,
        /// The channel that occurs more than once.
        channel: String,
    },

    /// The multichannel contains an empty channel.
    #[error("multichannel '{0}' contains an empty channel")]
    EmptyChannel(String),

    /// A platform selector was applied to a multichannel, e.g.
    /// `defaults[linux-64]`. Platform selectors can only be applied to the
    /// channels of a multichannel.
    #[error(
        "'{name}' is a multichannel, a platform selector cannot be applied to it; apply it to its channels instead"
    )]
    PlatformSelectorOnMultiChannel {
        /// The name of the multichannel.
        name: String,
    },

    /// A channel could not be parsed.
    #[error(transparent)]
    InvalidChannel(#[from] ParseChannelError),
}

impl MultiChannel {
    /// Returns true if `name` can be used as the name of a multichannel.
    ///
    /// A name must be non-empty and must not contain a path separator, a `:`
    /// (which every URL and Windows path contains), a `,`, a `=`, a
    /// platform selector bracket (`[`, `]`) or whitespace. This keeps a multichannel name distinguishable from a
    /// channel URL or path and makes it usable in the
    /// `NAME=CHANNEL,CHANNEL,...` syntax of [`ChannelSpecifier`].
    pub fn is_valid_name(name: &str) -> bool {
        !name.is_empty()
            && !name.contains(['/', '\\', ':', ',', '=', '[', ']'])
            && !name.chars().any(char::is_whitespace)
    }
}

impl MultiChannels {
    /// Creates an empty set of multichannel definitions.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true if no multichannel is defined.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the number of defined multichannels.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns true if a multichannel called `name` is defined.
    pub fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// Returns the channels of the multichannel called `name`, if defined.
    pub fn get(&self, name: &str) -> Option<&[NamedChannelOrUrl]> {
        self.0.get(name).map(Vec::as_slice)
    }

    /// Defines the multichannel `name`, replacing and returning a previous
    /// definition with the same name. The definition is not validated, see
    /// [`MultiChannels::validate_definition`].
    pub fn insert(
        &mut self,
        name: impl Into<String>,
        channels: Vec<NamedChannelOrUrl>,
    ) -> Option<Vec<NamedChannelOrUrl>> {
        self.0.insert(name.into(), channels)
    }

    /// Removes and returns the definition of the multichannel `name`.
    pub fn remove(&mut self, name: &str) -> Option<Vec<NamedChannelOrUrl>> {
        self.0.shift_remove(name)
    }

    /// Iterates over the definitions in order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[NamedChannelOrUrl])> {
        self.0
            .iter()
            .map(|(name, channels)| (name.as_str(), channels.as_slice()))
    }

    /// Checks every definition, see [`MultiChannels::validate_definition`].
    pub fn validate(&self) -> Result<(), MultiChannelError> {
        self.iter()
            .try_for_each(|(name, channels)| self.validate_definition(name, channels))
    }

    /// Checks that `name` and `channels` form a valid multichannel
    /// definition given these definitions: the name is valid, there is at
    /// least one channel, no channel is empty or has an invalid platform
    /// selector, no channel is named after a multichannel, and no channel
    /// occurs more than once.
    ///
    /// Duplicates are detected by how the channels are written. Use
    /// [`MultiChannels::resolve`] to also detect channels that are written
    /// differently but resolve to the same URL.
    pub fn validate_definition(
        &self,
        name: &str,
        channels: &[NamedChannelOrUrl],
    ) -> Result<(), MultiChannelError> {
        if !MultiChannel::is_valid_name(name) {
            return Err(MultiChannelError::InvalidName(name.to_string()));
        }
        if channels.is_empty() {
            return Err(MultiChannelError::Empty(name.to_string()));
        }
        let mut seen = std::collections::HashSet::new();
        for channel in channels {
            let (_, base) = parse_platforms(channel.as_str()).map_err(ParseChannelError::from)?;
            if base.is_empty() {
                return Err(MultiChannelError::EmptyChannel(name.to_string()));
            }
            if let NamedChannelOrUrl::Name(_) = channel
                && let member = base.trim_end_matches('/')
                && (member == name || self.contains(member))
            {
                return Err(MultiChannelError::Nested {
                    name: name.to_string(),
                    nested: member.to_string(),
                });
            }
            if !seen.insert(channel.as_str()) {
                return Err(MultiChannelError::DuplicateChannel {
                    name: name.to_string(),
                    channel: channel.to_string(),
                });
            }
        }
        Ok(())
    }

    /// Resolves the multichannel called `name`. Returns `None` if no such
    /// multichannel is defined.
    pub fn resolve(
        &self,
        name: &str,
        config: &ChannelConfig,
    ) -> Option<Result<MultiChannel, MultiChannelError>> {
        let channels = self.get(name)?;
        Some(self.resolve_definition(name, channels.to_vec(), config))
    }

    /// Resolves the multichannel `name` that consists of `channels` and
    /// checks that it is valid given these definitions.
    fn resolve_definition(
        &self,
        name: &str,
        channels: Vec<NamedChannelOrUrl>,
        config: &ChannelConfig,
    ) -> Result<MultiChannel, MultiChannelError> {
        self.validate_definition(name, &channels)?;
        let channels = channels
            .iter()
            .map(|channel| Channel::from_str(channel.as_str(), config))
            .collect::<Result<Vec<_>, _>>()?;

        let mut seen = std::collections::HashSet::new();
        for channel in &channels {
            if !seen.insert(&channel.base_url) {
                return Err(MultiChannelError::DuplicateChannel {
                    name: name.to_string(),
                    channel: channel.base_url.to_string(),
                });
            }
        }

        Ok(MultiChannel {
            name: name.to_string(),
            channels,
        })
    }
}

impl Index<&str> for MultiChannels {
    type Output = [NamedChannelOrUrl];

    fn index(&self, name: &str) -> &Self::Output {
        &self.0[name]
    }
}

impl From<IndexMap<String, Vec<NamedChannelOrUrl>>> for MultiChannels {
    fn from(definitions: IndexMap<String, Vec<NamedChannelOrUrl>>) -> Self {
        Self(definitions)
    }
}

impl FromIterator<(String, Vec<NamedChannelOrUrl>)> for MultiChannels {
    fn from_iter<I: IntoIterator<Item = (String, Vec<NamedChannelOrUrl>)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl Extend<(String, Vec<NamedChannelOrUrl>)> for MultiChannels {
    fn extend<I: IntoIterator<Item = (String, Vec<NamedChannelOrUrl>)>>(&mut self, iter: I) {
        self.0.extend(iter);
    }
}

impl IntoIterator for MultiChannels {
    type Item = (String, Vec<NamedChannelOrUrl>);
    type IntoIter = indexmap::map::IntoIter<String, Vec<NamedChannelOrUrl>>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl NamedChannelOrUrl {
    /// Resolves this channel against the given multichannel definitions: a
    /// name that refers to one of `multi_channels` resolves to that
    /// multichannel, anything else to a single channel, parsed like
    /// [`Channel::from_str`] so that a platform selector such as
    /// `conda-forge[linux-64]` is kept.
    ///
    /// A trailing `/` is ignored when looking up a name (`defaults/` refers
    /// to `defaults`), and a platform selector on a multichannel is an
    /// error.
    pub fn into_channel_or_multi_channel(
        self,
        multi_channels: &MultiChannels,
        config: &ChannelConfig,
    ) -> Result<ChannelOrMultiChannel, MultiChannelError> {
        if let NamedChannelOrUrl::Name(name) = &self {
            let (platforms, base) = parse_platforms(name).map_err(ParseChannelError::from)?;
            let base = base.trim_end_matches('/');
            if let Some(multi_channel) = multi_channels.resolve(base, config) {
                if platforms.is_some() {
                    return Err(MultiChannelError::PlatformSelectorOnMultiChannel {
                        name: base.to_string(),
                    });
                }
                return multi_channel.map(ChannelOrMultiChannel::MultiChannel);
            }
        }
        Ok(ChannelOrMultiChannel::Channel(Channel::from_str(
            self.as_str(),
            config,
        )?))
    }
}

/// A channel as it can be specified on the command line: a single channel,
/// or an inline multichannel written as `NAME=CHANNEL,CHANNEL,...`.
///
/// Only a valid multichannel name (see [`MultiChannel::is_valid_name`])
/// before the `=` makes a multichannel. URLs and Windows paths contain a `:`
/// and other paths a separator, so a channel that happens to contain a `=`
/// stays a channel.
///
/// ```
/// # use rattler_conda_types::ChannelSpecifier;
/// let spec: ChannelSpecifier = "defaults=https://repo.anaconda.com/pkgs/main,https://repo.anaconda.com/pkgs/r"
///     .parse()
///     .unwrap();
/// assert!(matches!(spec, ChannelSpecifier::MultiChannel { .. }));
///
/// let spec: ChannelSpecifier = "conda-forge".parse().unwrap();
/// assert!(matches!(spec, ChannelSpecifier::Channel(_)));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChannelSpecifier {
    /// A channel name, URL or path. A name may refer to a multichannel that
    /// is defined elsewhere, e.g. in the configuration.
    Channel(NamedChannelOrUrl),

    /// An inline multichannel called `name` that consists of `channels`.
    MultiChannel {
        /// The name of the multichannel.
        name: String,
        /// The channels of the multichannel, in order of preference.
        channels: Vec<NamedChannelOrUrl>,
    },
}

impl ChannelSpecifier {
    /// Resolves this specifier against the given multichannel definitions.
    ///
    /// A [`ChannelSpecifier::Channel`] is resolved with
    /// [`NamedChannelOrUrl::into_channel_or_multi_channel`]. The channels of
    /// an inline [`ChannelSpecifier::MultiChannel`] must not refer to
    /// another multichannel. An inline multichannel takes precedence over a
    /// definition in `multi_channels` with the same name.
    pub fn resolve(
        self,
        multi_channels: &MultiChannels,
        config: &ChannelConfig,
    ) -> Result<ChannelOrMultiChannel, MultiChannelError> {
        match self {
            ChannelSpecifier::Channel(channel) => {
                channel.into_channel_or_multi_channel(multi_channels, config)
            }
            ChannelSpecifier::MultiChannel { name, channels } => multi_channels
                .resolve_definition(&name, channels, config)
                .map(ChannelOrMultiChannel::MultiChannel),
        }
    }
}

/// An error that can occur when parsing a [`ChannelSpecifier`].
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ParseChannelSpecifierError {
    /// A channel of the multichannel is empty, e.g. `defaults=main,,r`.
    #[error(
        "expected NAME=CHANNEL,CHANNEL,... but '{0}' contains an empty channel (for example, defaults=pkgs/main,pkgs/r)"
    )]
    EmptyChannel(String),

    /// A channel could not be parsed.
    #[error("invalid channel '{channel}'")]
    InvalidChannel {
        /// The channel that could not be parsed.
        channel: String,
        /// The reason it could not be parsed.
        #[source]
        source: url::ParseError,
    },
}

impl FromStr for ChannelSpecifier {
    type Err = ParseChannelSpecifierError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let parse = |channel: &str| {
            NamedChannelOrUrl::from_str(channel).map_err(|source| {
                ParseChannelSpecifierError::InvalidChannel {
                    channel: channel.to_string(),
                    source,
                }
            })
        };

        let Some((name, channels)) = s
            .split_once('=')
            .filter(|(name, _)| MultiChannel::is_valid_name(name))
        else {
            return parse(s).map(ChannelSpecifier::Channel);
        };
        let channels = split_channels(channels)
            .map(|channel| {
                if channel.is_empty() {
                    Err(ParseChannelSpecifierError::EmptyChannel(s.to_string()))
                } else {
                    parse(channel)
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(ChannelSpecifier::MultiChannel {
            name: name.to_string(),
            channels,
        })
    }
}

/// Splits a comma-separated list of channels, except at commas inside a
/// platform selector (`conda-forge[linux-64,osx-64]`).
fn split_channels(s: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut end = false;
    std::iter::from_fn(move || {
        if end {
            return None;
        }
        for (index, char) in s[start..].char_indices() {
            match char {
                '[' => depth += 1,
                ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    let item = &s[start..start + index];
                    start += index + 1;
                    return Some(item);
                }
                _ => {}
            }
        }
        end = true;
        Some(&s[start..])
    })
}

impl Display for ChannelSpecifier {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelSpecifier::Channel(channel) => write!(f, "{channel}"),
            ChannelSpecifier::MultiChannel { name, channels } => {
                write!(f, "{name}=")?;
                for (index, channel) in channels.iter().enumerate() {
                    if index > 0 {
                        write!(f, ",")?;
                    }
                    write!(f, "{channel}")?;
                }
                Ok(())
            }
        }
    }
}

impl From<NamedChannelOrUrl> for ChannelSpecifier {
    fn from(channel: NamedChannelOrUrl) -> Self {
        ChannelSpecifier::Channel(channel)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn config() -> ChannelConfig {
        ChannelConfig::default_with_root_dir(PathBuf::from("/"))
    }

    fn defaults() -> MultiChannels {
        let mut multi_channels = MultiChannels::new();
        multi_channels.insert(
            "defaults",
            vec![
                "https://repo.anaconda.com/pkgs/main".parse().unwrap(),
                "https://repo.anaconda.com/pkgs/r".parse().unwrap(),
            ],
        );
        multi_channels
    }

    #[test]
    fn parse_channel_specifier() {
        assert_eq!(
            "conda-forge".parse::<ChannelSpecifier>().unwrap(),
            ChannelSpecifier::Channel(NamedChannelOrUrl::Name("conda-forge".to_string()))
        );
        assert_eq!(
            "defaults=pkgs/main,https://repo.anaconda.com/pkgs/r"
                .parse::<ChannelSpecifier>()
                .unwrap(),
            ChannelSpecifier::MultiChannel {
                name: "defaults".to_string(),
                channels: vec![
                    "pkgs/main".parse().unwrap(),
                    "https://repo.anaconda.com/pkgs/r".parse().unwrap(),
                ],
            }
        );

        // A URL or path with a `=` stays a channel.
        for channel in [
            "https://example.com/channel?token=abc",
            "./local=channel",
            "C:\\channels\\a=b",
        ] {
            assert!(
                matches!(
                    channel.parse::<ChannelSpecifier>().unwrap(),
                    ChannelSpecifier::Channel(_)
                ),
                "{channel}"
            );
        }

        assert_eq!(
            "defaults=main,,r".parse::<ChannelSpecifier>(),
            Err(ParseChannelSpecifierError::EmptyChannel(
                "defaults=main,,r".to_string()
            ))
        );
        assert!("defaults=".parse::<ChannelSpecifier>().is_err());
    }

    #[test]
    fn channel_specifier_display_roundtrip() {
        for s in ["conda-forge", "defaults=pkgs/main,https://example.com/r"] {
            assert_eq!(s.parse::<ChannelSpecifier>().unwrap().to_string(), s);
        }
    }

    #[test]
    fn resolve_named_multi_channel() {
        let resolved = NamedChannelOrUrl::Name("defaults".to_string())
            .into_channel_or_multi_channel(&defaults(), &config())
            .unwrap();
        assert_eq!(resolved.multi_channel_name(), Some("defaults"));
        let urls: Vec<_> = resolved
            .channels()
            .iter()
            .map(|channel| channel.base_url.as_str().to_string())
            .collect();
        assert_eq!(
            urls,
            [
                "https://repo.anaconda.com/pkgs/main/",
                "https://repo.anaconda.com/pkgs/r/"
            ]
        );

        let resolved = NamedChannelOrUrl::Name("conda-forge".to_string())
            .into_channel_or_multi_channel(&defaults(), &config())
            .unwrap();
        assert_eq!(resolved.multi_channel_name(), None);
        assert_eq!(resolved.channels()[0].name(), "conda-forge");
    }

    #[test]
    fn resolve_inline_multi_channel_overrides_definition() {
        let resolved: ChannelOrMultiChannel = "defaults=conda-forge"
            .parse::<ChannelSpecifier>()
            .unwrap()
            .resolve(&defaults(), &config())
            .unwrap();
        assert_eq!(resolved.channels().len(), 1);
        assert_eq!(resolved.channels()[0].name(), "conda-forge");

        // A channel name with a `/` resolves against the channel alias.
        let resolved = "defaults=pkgs/main"
            .parse::<ChannelSpecifier>()
            .unwrap()
            .resolve(&MultiChannels::new(), &config())
            .unwrap();
        assert_eq!(
            resolved.channels()[0].base_url.as_str(),
            "https://conda.anaconda.org/pkgs/main/"
        );
    }

    #[test]
    fn invalid_multi_channels() {
        let multi_channels = defaults();
        let resolve = |s: &str| {
            s.parse::<ChannelSpecifier>()
                .unwrap()
                .resolve(&multi_channels, &config())
        };

        assert_eq!(
            resolve("corp=conda-forge,defaults"),
            Err(MultiChannelError::Nested {
                name: "corp".to_string(),
                nested: "defaults".to_string()
            })
        );
        assert!(matches!(
            resolve("corp=conda-forge,conda-forge"),
            Err(MultiChannelError::DuplicateChannel { .. })
        ));
        // The same channel written differently is a duplicate too.
        assert!(matches!(
            resolve("corp=conda-forge,https://conda.anaconda.org/conda-forge"),
            Err(MultiChannelError::DuplicateChannel { .. })
        ));

        assert_eq!(
            MultiChannels::new().validate_definition("a/b", &[]),
            Err(MultiChannelError::InvalidName("a/b".to_string()))
        );
        assert_eq!(
            MultiChannels::new().validate_definition("empty", &[]),
            Err(MultiChannelError::Empty("empty".to_string()))
        );
    }

    #[test]
    fn platform_selectors() {
        let multi_channels = defaults();

        // Selectors on the channels of an inline multichannel are kept, also
        // with several platforms.
        let resolved = "grp=conda-forge[linux-64,osx-64],bioconda[noarch]"
            .parse::<ChannelSpecifier>()
            .unwrap()
            .resolve(&multi_channels, &config())
            .unwrap();
        let channels = resolved.channels();
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].name(), "conda-forge");
        assert_eq!(channels[0].platforms.as_ref().unwrap().len(), 2);
        assert_eq!(
            channels[1].base_url.as_str(),
            "https://conda.anaconda.org/bioconda/"
        );
        assert_eq!(channels[1].platforms.as_ref().unwrap().len(), 1);

        // And on channels of a definition.
        let mut with_selector = MultiChannels::new();
        with_selector.insert("grp", vec!["conda-forge[linux-64]".parse().unwrap()]);
        let resolved = with_selector.resolve("grp", &config()).unwrap().unwrap();
        assert_eq!(resolved.channels[0].name(), "conda-forge");
        assert!(resolved.channels[0].platforms.is_some());

        // A single channel keeps its selector too.
        let resolved = NamedChannelOrUrl::Name("conda-forge[linux-64]".to_string())
            .into_channel_or_multi_channel(&multi_channels, &config())
            .unwrap();
        assert_eq!(resolved.multi_channel_name(), None);
        assert_eq!(resolved.channels()[0].name(), "conda-forge");

        // A selector cannot be applied to a multichannel.
        assert_eq!(
            NamedChannelOrUrl::Name("defaults[linux-64]".to_string())
                .into_channel_or_multi_channel(&multi_channels, &config()),
            Err(MultiChannelError::PlatformSelectorOnMultiChannel {
                name: "defaults".to_string()
            })
        );
        assert!(!MultiChannel::is_valid_name("grp[linux-64]"));
    }

    #[test]
    fn trailing_slash_refers_to_multi_channel() {
        let resolved = NamedChannelOrUrl::Name("defaults/".to_string())
            .into_channel_or_multi_channel(&defaults(), &config())
            .unwrap();
        assert_eq!(resolved.multi_channel_name(), Some("defaults"));
    }

    #[test]
    fn invalid_channels_of_definition() {
        let multi_channels = defaults();
        let check = |channels: &[&str]| {
            let channels: Vec<NamedChannelOrUrl> =
                channels.iter().map(|c| c.parse().unwrap()).collect();
            multi_channels.validate_definition("grp", &channels)
        };
        assert_eq!(
            check(&["conda-forge", ""]),
            Err(MultiChannelError::EmptyChannel("grp".to_string()))
        );
        assert!(matches!(
            check(&["conda-forge[not-a-platform]"]),
            Err(MultiChannelError::InvalidChannel(_))
        ));
        // Nesting is detected through a selector or a trailing slash too.
        for nested in ["defaults[linux-64]", "defaults/"] {
            assert_eq!(
                check(&[nested]),
                Err(MultiChannelError::Nested {
                    name: "grp".to_string(),
                    nested: "defaults".to_string()
                }),
                "{nested}"
            );
        }
    }
}
