//! Version-matching constraints from conda `MatchSpecs`, as specified by
//! [CEP 29](https://conda.org/learn/ceps/cep-0029).
//!
//! [`VersionSpec`] represents the version portion of a `MatchSpec`, such as
//! `>=3.4,<4.0`. It supports equality, ranges, prefix matching, compatible
//! matching, and groups joined with `,` (and) or `|` (or).

mod constraint;
pub(crate) mod parse;

use std::{
    borrow::Cow,
    fmt::{Display, Formatter},
    str::FromStr,
};

use constraint::Constraint;
pub use parse::ParseConstraintError;
use serde::{Deserialize, Serialize, Serializer};
use thiserror::Error;

use crate::{
    ParseStrictness,
    ParseStrictness::Lenient,
    version::{ParseVersionError, StrictVersion, Version},
};

/// A relational comparison operator in a [`VersionSpec`] range clause.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub enum RangeOperator {
    /// Matches versions greater than the bound (`>`).
    Greater,
    /// Matches versions greater than or equal to the bound (`>=`).
    GreaterEquals,
    /// Matches versions less than the bound (`<`).
    Less,
    /// Matches versions less than or equal to the bound (`<=`).
    LessEquals,
}

impl RangeOperator {
    /// Returns the relational operator that negates this comparison.
    pub fn complement(self) -> Self {
        match self {
            RangeOperator::Greater => RangeOperator::LessEquals,
            RangeOperator::GreaterEquals => RangeOperator::Less,
            RangeOperator::Less => RangeOperator::GreaterEquals,
            RangeOperator::LessEquals => RangeOperator::Greater,
        }
    }
}

/// A conda-specific comparison operator in a [`VersionSpec`] strict-range clause.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub enum StrictRangeOperator {
    /// Matches versions beginning with the bound (`=` or a trailing `.*`).
    StartsWith,
    /// Excludes versions beginning with the bound (`!=...*`).
    NotStartsWith,
    /// Matches versions compatible with the bound (`~=`).
    Compatible,
    /// Excludes versions compatible with the bound (`!~=`).
    NotCompatible,
}

impl StrictRangeOperator {
    /// Returns the strict-range operator that negates this comparison.
    pub fn complement(self) -> Self {
        match self {
            StrictRangeOperator::StartsWith => StrictRangeOperator::NotStartsWith,
            StrictRangeOperator::NotStartsWith => StrictRangeOperator::StartsWith,
            StrictRangeOperator::Compatible => StrictRangeOperator::NotCompatible,
            StrictRangeOperator::NotCompatible => StrictRangeOperator::Compatible,
        }
    }
}

/// An equality comparison operator in a [`VersionSpec`] exact clause.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub enum EqualityOperator {
    /// Matches the exact version (`==`).
    Equals,
    /// Excludes the exact version (`!=`).
    NotEquals,
}

impl EqualityOperator {
    /// Returns the equality operator that negates this comparison.
    pub fn complement(self) -> Self {
        match self {
            EqualityOperator::Equals => EqualityOperator::NotEquals,
            EqualityOperator::NotEquals => EqualityOperator::Equals,
        }
    }
}

/// The comparison operator parsed from one conda version-constraint clause.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize)]
pub enum VersionOperators {
    /// A standard relational range operator.
    Range(RangeOperator),
    /// A conda-specific strict range operator.
    StrictRange(StrictRangeOperator),
    /// An equality operator.
    Exact(EqualityOperator),
}

/// Connects child constraints in a grouped [`VersionSpec`].
///
/// `,` requires every constraint to match; `|` requires at least one.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub enum LogicalOperator {
    /// Requires every constraint in the group to match (written as `,`).
    And,

    /// Requires at least one constraint in the group to match (written as `|`).
    Or,
}

impl LogicalOperator {
    /// Returns the logical operator that negates this connector.
    pub fn complement(self) -> Self {
        match self {
            LogicalOperator::And => LogicalOperator::Or,
            LogicalOperator::Or => LogicalOperator::And,
        }
    }
}

/// A parsed conda version constraint.
///
/// This is the version-matching portion of a conda `MatchSpec`, specified by
/// [CEP 29](https://conda.org/learn/ceps/cep-0029).
///
/// ```
/// # use rattler_conda_version::{ParseStrictness, Version, VersionSpec};
/// # use std::str::FromStr;
/// let spec = VersionSpec::from_str(">=1.2,<2", ParseStrictness::Lenient).unwrap();
/// assert!(spec.matches(&Version::from_str("1.5", ParseStrictness::Strict).unwrap()));
/// assert!(!spec.matches(&Version::from_str("2.0", ParseStrictness::Strict).unwrap()));
/// ```
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum VersionSpec {
    /// An explicitly absent version constraint (`!`).
    None,
    /// Any version (`*`).
    Any,
    /// A relational comparison against a version.
    Range(RangeOperator, Version),
    /// A conda-specific strict comparison against a version.
    StrictRange(StrictRangeOperator, StrictVersion),
    /// An equality comparison against a version.
    Exact(EqualityOperator, Version),
    /// A group joined by a logical operator.
    Group(LogicalOperator, Vec<VersionSpec>),
}

/// An error while parsing a complete conda version specification.
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Eq, PartialEq, Error)]
pub enum ParseVersionSpecError {
    /// A version inside the specification is invalid.
    #[error(transparent)]
    InvalidVersion(#[from] ParseVersionError),

    /// The constraint syntax is invalid.
    #[error(transparent)]
    InvalidConstraint(#[from] ParseConstraintError),
}

impl From<Constraint> for VersionSpec {
    fn from(constraint: Constraint) -> Self {
        match constraint {
            Constraint::Any => VersionSpec::Any,
            Constraint::Comparison(op, ver) => VersionSpec::Range(op, ver),
            Constraint::StrictComparison(op, ver) => {
                VersionSpec::StrictRange(op, StrictVersion::from(ver))
            }
            Constraint::Exact(e, ver) => VersionSpec::Exact(e, ver),
        }
    }
}

impl FromStr for VersionSpec {
    type Err = ParseVersionSpecError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        VersionSpec::from_str(s, ParseStrictness::Lenient)
    }
}

impl VersionSpec {
    /// Parses the version expression from a conda match spec with the requested strictness.
    ///
    /// Use [`ParseStrictness::Strict`] for newly authored specifications and
    /// [`ParseStrictness::Lenient`] for existing user input or metadata.
    pub fn from_str(
        source: &str,
        strictness: ParseStrictness,
    ) -> Result<Self, ParseVersionSpecError> {
        parse::version_spec_parser(source, strictness)
            .map_err(ParseVersionSpecError::InvalidConstraint)
    }
}

impl Display for VersionOperators {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            VersionOperators::Range(r) => write!(f, "{r}"),
            VersionOperators::StrictRange(r) => write!(f, "{r}"),
            VersionOperators::Exact(r) => write!(f, "{r}"),
        }
    }
}

impl Display for RangeOperator {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            RangeOperator::Greater => write!(f, ">"),
            RangeOperator::GreaterEquals => write!(f, ">="),
            RangeOperator::Less => write!(f, "<"),
            RangeOperator::LessEquals => write!(f, "<="),
        }
    }
}

impl Display for StrictRangeOperator {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            StrictRangeOperator::StartsWith => write!(f, "="),
            StrictRangeOperator::NotStartsWith => write!(f, "!=startswith"),
            StrictRangeOperator::Compatible => write!(f, "~="),
            StrictRangeOperator::NotCompatible => write!(f, "!~="),
        }
    }
}

impl Display for EqualityOperator {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Equals => write!(f, "=="),
            Self::NotEquals => write!(f, "!="),
        }
    }
}

impl Display for LogicalOperator {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            LogicalOperator::And => write!(f, ","),
            LogicalOperator::Or => write!(f, "|"),
        }
    }
}

impl Display for VersionSpec {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        fn write(
            spec: &VersionSpec,
            f: &mut Formatter<'_>,
            parent_op: Option<LogicalOperator>,
        ) -> std::fmt::Result {
            match spec {
                VersionSpec::Any => write!(f, "*"),
                VersionSpec::StrictRange(op, version) => match op {
                    StrictRangeOperator::StartsWith => write!(f, "{version}.*"),
                    StrictRangeOperator::NotStartsWith => write!(f, "!={version}.*"),
                    op => write!(f, "{op}{version}"),
                },
                VersionSpec::Range(op, version) => {
                    write!(f, "{op}{version}")
                }
                VersionSpec::Exact(op, version) => {
                    write!(f, "{op}{version}")
                }
                VersionSpec::Group(op, group) => {
                    let requires_parenthesis = matches!(
                        (op, parent_op),
                        (LogicalOperator::Or, Some(LogicalOperator::And))
                    );

                    if requires_parenthesis {
                        write!(f, "(")?;
                    }
                    for (i, spec) in group.iter().enumerate() {
                        if i > 0 {
                            write!(f, "{op}")?;
                        }
                        write(spec, f, Some(*op))?;
                    }
                    if requires_parenthesis {
                        write!(f, ")")?;
                    }
                    Ok(())
                }
                VersionSpec::None => write!(f, "!"),
            }
        }

        write(self, f, None)
    }
}

impl Serialize for VersionSpec {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.to_string().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for VersionSpec {
    fn deserialize<D>(deserializer: D) -> Result<VersionSpec, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = Cow::<'de, str>::deserialize(deserializer)?;
        VersionSpec::from_str(&s, Lenient).map_err(serde::de::Error::custom)
    }
}

impl VersionSpec {
    /// Evaluates this conda version constraint against `version`.
    pub fn matches(&self, version: &Version) -> bool {
        match self {
            VersionSpec::None => false,
            VersionSpec::Any => true,
            VersionSpec::Exact(EqualityOperator::Equals, limit) => limit == version,
            VersionSpec::Exact(EqualityOperator::NotEquals, limit) => limit != version,
            VersionSpec::Range(RangeOperator::Greater, limit) => version > limit,
            VersionSpec::Range(RangeOperator::GreaterEquals, limit) => version >= limit,
            VersionSpec::Range(RangeOperator::Less, limit) => version < limit,
            VersionSpec::Range(RangeOperator::LessEquals, limit) => version <= limit,
            VersionSpec::StrictRange(StrictRangeOperator::StartsWith, limit) => {
                version.starts_with(limit)
            }
            VersionSpec::StrictRange(StrictRangeOperator::NotStartsWith, limit) => {
                !version.starts_with(limit)
            }
            VersionSpec::StrictRange(StrictRangeOperator::Compatible, limit) => {
                version.compatible_with(limit)
            }
            VersionSpec::StrictRange(StrictRangeOperator::NotCompatible, limit) => {
                !version.compatible_with(limit)
            }
            VersionSpec::Group(LogicalOperator::And, group) => {
                group.iter().all(|spec| spec.matches(version))
            }
            VersionSpec::Group(LogicalOperator::Or, group) => {
                group.iter().any(|spec| spec.matches(version))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use assert_matches::assert_matches;
    use rstest::rstest;

    use crate::{
        ParseStrictness, Version, VersionSpec,
        version::{ParseVersionError, ParseVersionErrorKind, StrictVersion},
        version_spec::{
            EqualityOperator, LogicalOperator, ParseVersionSpecError, RangeOperator,
            StrictRangeOperator, parse::ParseConstraintError,
        },
    };
    use EqualityOperator::Equals;
    use LogicalOperator::{And, Or};
    use RangeOperator::LessEquals;

    #[test]
    fn test_simple() {
        assert_eq!(
            VersionSpec::from_str("==1.2.3", ParseStrictness::Strict),
            Ok(VersionSpec::Exact(
                EqualityOperator::Equals,
                Version::from_str("1.2.3", ParseStrictness::Strict).unwrap(),
            ))
        );
        assert_eq!(
            VersionSpec::from_str(">=1.2.3", ParseStrictness::Strict),
            Ok(VersionSpec::Range(
                RangeOperator::GreaterEquals,
                Version::from_str("1.2.3", ParseStrictness::Strict).unwrap(),
            ))
        );
        assert_eq!(
            VersionSpec::from_str("=1.2.3", ParseStrictness::Strict),
            Ok(VersionSpec::StrictRange(
                StrictRangeOperator::StartsWith,
                StrictVersion::from_str("1.2.3").unwrap(),
            ))
        );
    }

    #[test]
    fn test_group() {
        assert_eq!(
            VersionSpec::from_str(">=1.2.3,<2.0.0", ParseStrictness::Strict),
            Ok(VersionSpec::Group(
                LogicalOperator::And,
                vec![
                    VersionSpec::Range(
                        RangeOperator::GreaterEquals,
                        Version::from_str("1.2.3", ParseStrictness::Strict).unwrap(),
                    ),
                    VersionSpec::Range(
                        RangeOperator::Less,
                        Version::from_str("2.0.0", ParseStrictness::Strict).unwrap()
                    ),
                ],
            ))
        );
        assert_eq!(
            VersionSpec::from_str(">=1.2.3|<1.0.0", ParseStrictness::Strict),
            Ok(VersionSpec::Group(
                LogicalOperator::Or,
                vec![
                    VersionSpec::Range(
                        RangeOperator::GreaterEquals,
                        Version::from_str("1.2.3", ParseStrictness::Strict).unwrap(),
                    ),
                    VersionSpec::Range(
                        RangeOperator::Less,
                        Version::from_str("1.0.0", ParseStrictness::Strict).unwrap()
                    ),
                ],
            ))
        );
        assert_eq!(
            VersionSpec::from_str("((>=1.2.3)|<1.0.0)", ParseStrictness::Strict),
            Ok(VersionSpec::Group(
                LogicalOperator::Or,
                vec![
                    VersionSpec::Range(
                        RangeOperator::GreaterEquals,
                        Version::from_str("1.2.3", ParseStrictness::Strict).unwrap(),
                    ),
                    VersionSpec::Range(
                        RangeOperator::Less,
                        Version::from_str("1.0.0", ParseStrictness::Strict).unwrap()
                    ),
                ],
            ))
        );
    }

    #[test]
    fn test_group_flattening() {
        let exact = |v: &str| {
            VersionSpec::Exact(
                Equals,
                Version::from_str(v, ParseStrictness::Strict).unwrap(),
            )
        };
        let le = |v: &str| {
            VersionSpec::Range(
                LessEquals,
                Version::from_str(v, ParseStrictness::Strict).unwrap(),
            )
        };

        // A single-element parenthesized group is unwrapped, not nested.
        assert_eq!(
            VersionSpec::from_str("1.2.3,(4.5.6),<=7.8.9", ParseStrictness::Lenient),
            Ok(VersionSpec::Group(
                And,
                vec![exact("1.2.3"), exact("4.5.6"), le("7.8.9")]
            ))
        );

        // Nested `Or` groups of the same operator are flattened into one.
        assert_eq!(
            VersionSpec::from_str("((1.2.3)|(4.5.6))|<=7.8.9", ParseStrictness::Lenient),
            Ok(VersionSpec::Group(
                Or,
                vec![exact("1.2.3"), exact("4.5.6"), le("7.8.9")]
            ))
        );

        // `,` binds tighter than `|`, producing a nested `And` inside an `Or`.
        assert_eq!(
            VersionSpec::from_str("1.2.3,4.5.6|<=7.8.9", ParseStrictness::Lenient),
            Ok(VersionSpec::Group(
                Or,
                vec![
                    VersionSpec::Group(And, vec![exact("1.2.3"), exact("4.5.6")]),
                    le("7.8.9"),
                ]
            ))
        );

        // Redundant parentheses collapse to a single constraint.
        assert_eq!(
            VersionSpec::from_str("((((1.5))))", ParseStrictness::Lenient),
            Ok(exact("1.5"))
        );
    }

    #[test]
    fn test_matches() {
        let v1 = Version::from_str("1.2.0", ParseStrictness::Strict).unwrap();
        let vs1 = VersionSpec::from_str(">=1.2.3,<2.0.0", ParseStrictness::Strict).unwrap();
        assert!(!vs1.matches(&v1));

        let vs2 = VersionSpec::from_str("==1.2.0", ParseStrictness::Strict).unwrap();
        assert!(vs2.matches(&v1));

        let v2 = Version::from_str("1.2.3", ParseStrictness::Strict).unwrap();
        assert!(vs1.matches(&v2));
        assert!(!vs2.matches(&v2));

        let v3 = Version::from_str("1!1.2.3", ParseStrictness::Strict).unwrap();

        assert!(!vs1.matches(&v3));
        assert!(!vs2.matches(&v3));

        let vs3 = VersionSpec::from_str(">=1!1.2,<1!2", ParseStrictness::Strict).unwrap();
        assert!(vs3.matches(&v3));

        let vs4 = VersionSpec::from_str("1!1.2.*", ParseStrictness::Strict).unwrap();
        assert!(vs4.matches(&v3));
    }

    #[test]
    fn issue_204() {
        assert!(VersionSpec::from_str(">=3.8<3.9", ParseStrictness::Strict).is_err());
    }

    #[rstest]
    #[case("2.38.*", true)]
    #[case("2.38.0.*", true)]
    #[case("2.38.0.1*", false)]
    #[case("2.38.0a.*", false)]
    fn issue_685(#[case] spec: &str, #[case] starts_with: bool) {
        let spec = VersionSpec::from_str(spec, ParseStrictness::Strict).unwrap();
        let version = &Version::from_str("2.38", ParseStrictness::Strict).unwrap();
        assert_eq!(spec.matches(version), starts_with);
    }

    #[rstest]
    #[case(">=3.7b,<3.7c", "3.7b_", true)]
    #[case(">=3.7b,<3.7c", "3.7c_", false)]
    #[case("3.7b.*", "3.7b_", true)]
    #[case("3.7b0.*", "3.7b_", false)]
    #[case("3.7b_.*", "3.7b", false)]
    #[case("~=3.7.0b", "3.7.0b_", true)]
    #[case("1.0dev.*", "1.0dev_", false)]
    fn issue_3196(#[case] spec: &str, #[case] version: &str, #[case] matches: bool) {
        let spec = VersionSpec::from_str(spec, ParseStrictness::Strict).unwrap();
        let version = &Version::from_str(version, ParseStrictness::Strict).unwrap();
        assert_eq!(spec.matches(version), matches);
    }

    #[test]
    fn issue_225() {
        let spec = VersionSpec::from_str("~=2.4", ParseStrictness::Strict).unwrap();
        assert!(!spec.matches(&Version::from_str("3.1", ParseStrictness::Strict).unwrap()));
        assert!(spec.matches(&Version::from_str("2.4", ParseStrictness::Strict).unwrap()));
        assert!(spec.matches(&Version::from_str("2.5", ParseStrictness::Strict).unwrap()));
        assert!(!spec.matches(&Version::from_str("2.1", ParseStrictness::Strict).unwrap()));
    }

    #[test]
    fn issue_2949() {
        let spec_prefix = VersionSpec::from_str("1.1c.1.*", ParseStrictness::Strict).unwrap();
        assert!(
            spec_prefix.matches(&Version::from_str("1.1c0.1", ParseStrictness::Strict).unwrap())
        );
        assert!(
            spec_prefix.matches(&Version::from_str("1.1c.1", ParseStrictness::Strict).unwrap())
        );

        let spec_compatible = VersionSpec::from_str("~=1.1c.1.1", ParseStrictness::Strict).unwrap();
        assert!(
            spec_compatible
                .matches(&Version::from_str("1.1c0.1.2", ParseStrictness::Strict).unwrap())
        );
        assert!(
            spec_compatible
                .matches(&Version::from_str("1.1c.1.2", ParseStrictness::Strict).unwrap())
        );

        let spec_prefix_zero = VersionSpec::from_str("1.1c0.1.*", ParseStrictness::Strict).unwrap();
        assert!(
            spec_prefix_zero
                .matches(&Version::from_str("1.1c.1", ParseStrictness::Strict).unwrap())
        );
    }

    #[test]
    fn issue_235() {
        assert_eq!(
            VersionSpec::from_str(">2.10*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str(">=2.10", ParseStrictness::Strict).unwrap()
        );
    }

    #[test]
    fn issue_mkl_double() {
        assert_eq!(
            VersionSpec::from_str("2023.*.*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str("2023.*", ParseStrictness::Lenient).unwrap()
        );
        assert!(VersionSpec::from_str("2023.*.*", ParseStrictness::Strict).is_err());
        assert_matches!(
            VersionSpec::from_str("2023.*.0", ParseStrictness::Lenient).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::RegexConstraintsNotSupported
            )
        );
    }

    #[test]
    fn issue_722() {
        assert_eq!(
            VersionSpec::from_str("0.2.18.*.", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str("0.2.18.*", ParseStrictness::Lenient).unwrap()
        );

        assert!(VersionSpec::from_str("0.2.18.*.", ParseStrictness::Strict).is_err());
    }

    #[test]
    fn issue_1004() {
        assert_eq!(
            VersionSpec::from_str(">=2.*.*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str(">=2", ParseStrictness::Lenient).unwrap()
        );

        assert!(VersionSpec::from_str("0.2.18.*.*", ParseStrictness::Strict).is_err());
    }

    /// Dependencies in existing repodata use `-` in versions, e.g.
    /// `r-matrix >=1.2-10`. Lenient parsing reads those as `_`, strict parsing
    /// rejects them.
    #[test]
    fn dash_in_version_spec() {
        let lenient = |s| VersionSpec::from_str(s, ParseStrictness::Lenient);
        assert_eq!(
            lenient(">=1.2-10,<2.14.0-dev0").unwrap(),
            lenient(">=1.2_10,<2.14.0_dev0").unwrap()
        );
        assert!(
            lenient("<2.14.0-dev0")
                .unwrap()
                .matches(&Version::from_str("2.14.0rc1", ParseStrictness::Strict).unwrap())
        );
        assert!(
            !lenient(">=1.2-10")
                .unwrap()
                .matches(&Version::from_str("1.2.9", ParseStrictness::Strict).unwrap())
        );

        let is_dash_error = |error| {
            matches!(
                error,
                ParseVersionSpecError::InvalidConstraint(ParseConstraintError::InvalidVersion(
                    ParseVersionError {
                        kind: ParseVersionErrorKind::DashNotAllowed,
                        ..
                    }
                ))
            )
        };
        // Mixing `-` and `_` is ambiguous, conda rejects that as well.
        assert!(is_dash_error(lenient(">=1.2-10_1").unwrap_err()));
        assert!(is_dash_error(
            VersionSpec::from_str(">=1.2-10", ParseStrictness::Strict).unwrap_err()
        ));
    }

    #[test]
    fn issue_994() {
        // A wildcard immediately followed by a local version segment (e.g.
        // `3.4.*+aws`) used to be rejected as an unsupported regular
        // expression, because the version parser only consumes the release
        // part before the `*` and treats anything with a leftover `*` as a
        // regex. It should instead behave like a normal `StartsWith` glob,
        // additionally constrained to the given local version.
        let spec = VersionSpec::from_str("3.4.*+aws", ParseStrictness::Lenient).unwrap();
        assert!(spec.matches(&"3.4.0+aws".parse().unwrap()));
        assert!(spec.matches(&"3.4.3+aws".parse().unwrap()));
        assert!(!spec.matches(&"3.4.3+other".parse().unwrap()));
        assert!(!spec.matches(&"3.5.0+aws".parse().unwrap()));
        assert!(!spec.matches(&"3.4".parse().unwrap()));

        // The display form round trips.
        assert_eq!(
            VersionSpec::from_str(&spec.to_string(), ParseStrictness::Lenient).unwrap(),
            spec
        );

        // The undotted spelling of the wildcard works the same way.
        assert_eq!(
            VersionSpec::from_str("3.4*+aws", ParseStrictness::Lenient).unwrap(),
            spec
        );

        // The rendered form keeps the local version with the wildcard last.
        assert_eq!(spec.to_string(), "3.4+aws.*");

        // A wildcard without a release part, or with a local version that is
        // not a version, keeps the error it has without this change.
        for unsupported in ["*+aws", "3.4.*+", "3.4.*+*", "3.4.*++aws", "1.0,3.4.*+*"] {
            assert!(VersionSpec::from_str(unsupported, ParseStrictness::Lenient).is_err());
        }

        // Strict mode keeps rejecting a wildcard combined with an explicit
        // operator, exactly like it does without a local version.
        assert!(VersionSpec::from_str("3.4.*+aws", ParseStrictness::Strict).is_ok());
        assert!(VersionSpec::from_str("==3.4.*+aws", ParseStrictness::Strict).is_err());
        assert_eq!(
            VersionSpec::from_str("==3.4.*+aws", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str("==3.4+aws", ParseStrictness::Lenient).unwrap()
        );
    }

    #[test]
    fn issue_2679() {
        // A glob that does not trail the version is a glob pattern which conda maps to
        // a regular expression. Those are not supported, but the error should say so.
        for strictness in [ParseStrictness::Lenient, ParseStrictness::Strict] {
            assert_matches!(
                VersionSpec::from_str("*3.1", strictness).unwrap_err(),
                ParseVersionSpecError::InvalidConstraint(
                    ParseConstraintError::RegexConstraintsNotSupported
                )
            );
            assert_matches!(
                VersionSpec::from_str(">=*3.1", strictness).unwrap_err(),
                ParseVersionSpecError::InvalidConstraint(
                    ParseConstraintError::RegexConstraintsNotSupported
                )
            );
        }

        // A glob that trails the version is still a "starts with" constraint and a
        // lone glob is still "any".
        assert_eq!(
            VersionSpec::from_str("3.1*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::StrictRange(
                StrictRangeOperator::StartsWith,
                StrictVersion::from(Version::from_str("3.1").unwrap())
            )
        );
        assert_eq!(
            VersionSpec::from_str("*", ParseStrictness::Strict).unwrap(),
            VersionSpec::Any
        );
        assert_eq!(
            VersionSpec::from_str("*.*", ParseStrictness::Strict).unwrap(),
            VersionSpec::Any
        );
        assert_eq!(
            VersionSpec::from_str("*,<2", ParseStrictness::Strict).unwrap(),
            VersionSpec::Group(
                LogicalOperator::And,
                vec![
                    VersionSpec::Any,
                    VersionSpec::Range(RangeOperator::Less, Version::from_str("2").unwrap())
                ]
            )
        );
    }

    #[test]
    fn issue_bracket_printing() {
        let v = VersionSpec::from_str("(>=1,<2)|>3", ParseStrictness::Lenient).unwrap();
        assert_eq!(format!("{v}"), ">=1,<2|>3");

        let v = VersionSpec::from_str("(>=1|<2),>3", ParseStrictness::Lenient).unwrap();
        assert_eq!(format!("{v}"), "(>=1|<2),>3");

        let v = VersionSpec::from_str("(>=1|<2)|>3", ParseStrictness::Lenient).unwrap();
        assert_eq!(format!("{v}"), ">=1|<2|>3");

        let v = VersionSpec::from_str("(>=1,<2),>3", ParseStrictness::Lenient).unwrap();
        assert_eq!(format!("{v}"), ">=1,<2,>3");

        let v =
            VersionSpec::from_str("((>=1|>2),(>3|>4))|(>5,<6)", ParseStrictness::Lenient).unwrap();
        assert_eq!(format!("{v}"), "(>=1|>2),(>3|>4)|>5,<6");
    }

    #[test]
    fn issue_star_operator() {
        assert_eq!(
            VersionSpec::from_str(">=*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str("*", ParseStrictness::Lenient).unwrap()
        );
        assert_eq!(
            VersionSpec::from_str("==*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str("*", ParseStrictness::Lenient).unwrap()
        );
        assert_eq!(
            VersionSpec::from_str("=*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str("*", ParseStrictness::Lenient).unwrap()
        );
        assert_eq!(
            VersionSpec::from_str("~=*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str("*", ParseStrictness::Lenient).unwrap()
        );
        assert_eq!(
            VersionSpec::from_str("<=*", ParseStrictness::Lenient).unwrap(),
            VersionSpec::from_str("*", ParseStrictness::Lenient).unwrap()
        );

        assert_matches!(
            VersionSpec::from_str(">*", ParseStrictness::Lenient).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            )
        );
        assert_matches!(
            VersionSpec::from_str("!=*", ParseStrictness::Lenient).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            )
        );
        assert_matches!(
            VersionSpec::from_str("<*", ParseStrictness::Lenient).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            )
        );

        assert_matches!(
            VersionSpec::from_str(">=*", ParseStrictness::Strict).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            )
        );
        assert_matches!(
            VersionSpec::from_str("==*", ParseStrictness::Strict).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            )
        );
        assert_matches!(
            VersionSpec::from_str("=*", ParseStrictness::Strict).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            )
        );
        assert_matches!(
            VersionSpec::from_str("~=*", ParseStrictness::Strict).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            )
        );
        assert_matches!(
            VersionSpec::from_str("<=*", ParseStrictness::Strict).unwrap_err(),
            ParseVersionSpecError::InvalidConstraint(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            )
        );
    }
}
