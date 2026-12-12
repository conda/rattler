use nom::{
    IResult, Parser,
    branch::alt,
    bytes::complete::{tag, take_while, take_while1},
    character::complete::{char, multispace0},
    combinator::{all_consuming, map, opt},
    error::{ErrorKind, ParseError},
    multi::separated_list1,
    sequence::{delimited, preceded, terminated},
};
use thiserror::Error;

use crate::{
    ParseStrictness,
    version::{ParseVersionError, ParseVersionErrorKind, parse::version_parser},
    version_spec::{
        EqualityOperator, LogicalOperator, RangeOperator, StrictRangeOperator, VersionOperators,
        VersionSpec, constraint::Constraint,
    },
};
use ParseStrictness::{Lenient, Strict};

#[derive(Debug, Clone, Error, Eq, PartialEq)]
enum ParseVersionOperatorError<'i> {
    #[error("invalid operator '{0}'")]
    InvalidOperator(&'i str),
    #[error("expected version operator")]
    ExpectedOperator,
}

/// Parses a version operator, returns an error if the operator is not
/// recognized or not found.
fn operator_parser(input: &str) -> IResult<&str, VersionOperators, ParseVersionOperatorError<'_>> {
    // Take anything that looks like an operator.
    let (rest, operator_str) = take_while1(|c| matches!(c, '=' | '!' | '<' | '>' | '~'))(input)
        .map_err(|_err: nom::Err<nom::error::Error<&str>>| {
            nom::Err::Error(ParseVersionOperatorError::ExpectedOperator)
        })?;

    let op = match operator_str {
        "==" => VersionOperators::Exact(EqualityOperator::Equals),
        "!=" => VersionOperators::Exact(EqualityOperator::NotEquals),
        "<=" => VersionOperators::Range(RangeOperator::LessEquals),
        ">=" => VersionOperators::Range(RangeOperator::GreaterEquals),
        "<" => VersionOperators::Range(RangeOperator::Less),
        ">" => VersionOperators::Range(RangeOperator::Greater),
        "=" => VersionOperators::StrictRange(StrictRangeOperator::StartsWith),
        "~=" => VersionOperators::StrictRange(StrictRangeOperator::Compatible),
        _ => {
            return Err(nom::Err::Failure(
                ParseVersionOperatorError::InvalidOperator(operator_str),
            ));
        }
    };

    Ok((rest, op))
}

/// An error while parsing one conda version constraint.
#[derive(Debug, Clone, Error, Eq, PartialEq)]
pub enum ParseConstraintError {
    /// A wildcard was combined with an operator that cannot use one.
    #[error("'*' is incompatible with '{0}' operator'")]
    GlobVersionIncompatibleWithOperator(VersionOperators),
    /// The input uses a regular-expression constraint, which conda does not support here.
    #[error("regex constraints are not supported")]
    RegexConstraintsNotSupported,
    /// The input looks like an unterminated regular-expression constraint.
    #[error("unterminated unsupported regular expression")]
    UnterminatedRegex,
    /// The input contains an unrecognized comparison operator.
    #[error("invalid operator '{0}'")]
    InvalidOperator(String),
    /// The version following an operator is invalid.
    #[error(transparent)]
    InvalidVersion(#[from] ParseVersionError),
    /// A bare version is ambiguous in strict parsing mode.
    #[error("missing range specifier for '{0}'. Did you mean '=={0}' or '{0}.*'?")]
    AmbiguousVersion(String),
    /// The constraint does not contain a version.
    #[error("expected a version")]
    ExpectedVersion,
    /// The parser encountered trailing input.
    #[error("encountered more characters but expected none")]
    ExpectedEof,
    /// The underlying parser rejected the input.
    #[error("{0:?}")]
    Nom(ErrorKind),

    /// The wildcard pattern is not valid in the selected strictness mode.
    #[error("invalid glob pattern")]
    InvalidGlob,
}

impl<'i> ParseError<&'i str> for ParseConstraintError {
    fn from_error_kind(_: &'i str, kind: ErrorKind) -> Self {
        ParseConstraintError::Nom(kind)
    }

    fn append(_: &'i str, _: ErrorKind, other: Self) -> Self {
        other
    }
}

/// Parses a regex constraint. Returns an error if no terminating `$` is found.
fn regex_constraint_parser(
    _strictness: ParseStrictness,
) -> impl FnMut(&str) -> IResult<&str, Constraint, ParseConstraintError> {
    move |input: &str| {
        let (_rest, (preceder, _, terminator)) =
            (opt(char('^')), take_while(|c| c != '$'), opt(char('$'))).parse(input)?;
        match (preceder, terminator) {
            (None, None) => Err(nom::Err::Error(ParseConstraintError::UnterminatedRegex)),
            (_, None) | (None, _) => {
                Err(nom::Err::Failure(ParseConstraintError::UnterminatedRegex))
            }
            _ => Err(nom::Err::Failure(
                ParseConstraintError::RegexConstraintsNotSupported,
            )),
        }
    }
}

/// Returns true if the character can be part of the version of a constraint,
/// including the `*` used for glob patterns.
fn is_version_character(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '!' | '-' | '_' | '.' | '*' | '+')
}

/// Parses an any constraint. This matches "*" and ".*".
fn any_constraint_parser(
    strictness: ParseStrictness,
) -> impl FnMut(&str) -> IResult<&str, Constraint, ParseConstraintError> {
    move |input: &str| {
        let (remaining, (_, trailing)) = (tag("*"), opt(tag(".*"))).parse(input)?;

        // `*.*` is not allowed in strict mode
        if trailing.is_some() && strictness == ParseStrictness::Strict {
            return Err(nom::Err::Failure(ParseConstraintError::InvalidGlob));
        }

        // Only a glob that stands on its own is an "any" constraint. If the glob is
        // followed by more version characters (e.g. `*3.1`) this is a glob pattern
        // which is handled by the logical constraint parser.
        if remaining.starts_with(is_version_character) {
            return Err(nom::Err::Error(ParseConstraintError::ExpectedVersion));
        }

        Ok((remaining, Constraint::Any))
    }
}

/// Parses a constraint with an operator in front of it.
fn logical_constraint_parser(
    strictness: ParseStrictness,
) -> impl FnMut(&str) -> IResult<&str, Constraint, ParseConstraintError> {
    move |input: &str| {
        // Parse the optional preceding operator
        let (input, op) = match operator_parser(input) {
            Err(
                nom::Err::Failure(ParseVersionOperatorError::InvalidOperator(op))
                | nom::Err::Error(ParseVersionOperatorError::InvalidOperator(op)),
            ) => {
                return Err(nom::Err::Failure(ParseConstraintError::InvalidOperator(
                    op.to_owned(),
                )));
            }
            Err(nom::Err::Error(_)) => (input, None),
            Ok((rest, op)) => (rest, Some(op)),
            _ => unreachable!(),
        };

        // Take everything that looks like a version and use that to parse the version.
        // Any error means no characters were detected that belong to the
        // version.
        let (rest, version_str) = take_while1::<_, _, (&str, ErrorKind)>(is_version_character)(
            input,
        )
        .map_err(|_err| {
            nom::Err::Error(ParseConstraintError::InvalidVersion(ParseVersionError {
                kind: ParseVersionErrorKind::Empty,
                version: String::from(""),
            }))
        })?;

        // Handle the case where no version was specified. These cases don't make any
        // sense (e.g. ``>=*``) but they do exist in the wild. This code here
        // tries to map it to something that at least makes some sort of sense.
        // But this is not the case for everything, for instance what
        // what is meant with `!=*` or `<*`?
        // See: https://github.com/AnacondaRecipes/repodata-hotfixes/issues/220
        if version_str == "*" {
            let op = op.expect(
                "if no operator was specified for the star then this is not a logical constraint",
            );

            if strictness == Strict {
                return Err(nom::Err::Failure(
                    ParseConstraintError::GlobVersionIncompatibleWithOperator(op),
                ));
            }

            return match op {
                VersionOperators::Range(
                    RangeOperator::GreaterEquals | RangeOperator::LessEquals,
                )
                | VersionOperators::StrictRange(
                    StrictRangeOperator::Compatible | StrictRangeOperator::StartsWith,
                )
                | VersionOperators::Exact(EqualityOperator::Equals) => Ok((rest, Constraint::Any)),
                op => {
                    return Err(nom::Err::Failure(
                        ParseConstraintError::GlobVersionIncompatibleWithOperator(op),
                    ));
                }
            };
        }

        // Versions cannot contain `-`, but existing specs (e.g. dependencies in repodata) use it
        // as a segment separator. Like conda, lenient parsing reads those dashes as underscores
        // as long as the version does not use underscores as well.
        let normalized_version;
        let version_str =
            if strictness == Lenient && version_str.contains('-') && !version_str.contains('_') {
                normalized_version = version_str.replace('-', "_");
                normalized_version.as_str()
            } else {
                version_str
            };

        // A wildcard can be followed by a local version segment, e.g.
        // `3.4.*+aws`. The version grammar has no notion of a `*` occurring
        // before the end of the string, so parsing `version_str` as a single
        // version below only consumes the release part and leaves a
        // remainder like `.*+aws`, which the generic fallback further down
        // rejects as an unsupported regular expression (see #994). Handle
        // this shape explicitly: split off the release part before the
        // wildcard and the local part after it, re-join them into the
        // version that is actually compared against (`3.4+aws`), and route
        // the operator through the same rules used for a bare wildcard.
        if let Some(local_idx) = version_str.find('+') {
            let (release_part, local_part) = version_str.split_at(local_idx);
            // `*+local` has no release to start with, and a local part that is
            // not a version, e.g. `3.4.*+`, is left to the generic handling.
            let base_release = release_part
                .strip_suffix(".*")
                .or_else(|| release_part.strip_suffix('*'));
            let base_version = base_release.and_then(|base_release| {
                let base_version_str = format!("{base_release}{local_part}");
                match version_parser(&base_version_str) {
                    Ok(("", version)) => Some(version),
                    _ => None,
                }
            });
            if let Some(base_version) = base_version {
                let resolved_op = match (op, strictness) {
                    (Some(VersionOperators::Exact(EqualityOperator::NotEquals)), _) => {
                        VersionOperators::StrictRange(StrictRangeOperator::NotStartsWith)
                    }
                    (
                        Some(VersionOperators::Range(
                            RangeOperator::GreaterEquals | RangeOperator::Greater,
                        )),
                        Lenient,
                    ) => VersionOperators::Range(RangeOperator::GreaterEquals),
                    (Some(op), Lenient) => op,
                    (Some(op), Strict) => {
                        return Err(nom::Err::Failure(
                            ParseConstraintError::GlobVersionIncompatibleWithOperator(op),
                        ));
                    }
                    (None, _) => VersionOperators::StrictRange(StrictRangeOperator::StartsWith),
                };
                return match resolved_op {
                    VersionOperators::Range(r) => {
                        Ok((rest, Constraint::Comparison(r, base_version)))
                    }
                    VersionOperators::Exact(e) => Ok((rest, Constraint::Exact(e, base_version))),
                    VersionOperators::StrictRange(s) => {
                        Ok((rest, Constraint::StrictComparison(s, base_version)))
                    }
                };
            }
        }

        // Conda turns a version that contains a glob which is not part of a trailing
        // wildcard (e.g. `*3.1` or `1.*.3`) into a regular expression. Those are not
        // supported here. Without this check the version itself fails to parse which
        // hides the actual reason from the user.
        if contains_non_trailing_glob(version_str) {
            return Err(nom::Err::Failure(
                ParseConstraintError::RegexConstraintsNotSupported,
            ));
        }

        // Parse the string as a version
        let (version_rest, version) = version_parser(version_str).map_err(|e| {
            e.map(|e| {
                ParseConstraintError::InvalidVersion(ParseVersionError {
                    kind: e,
                    version: String::from(""),
                })
            })
        })?;

        // Convert the operator and the wildcard to something understandable
        let op = match (version_rest, op, strictness) {
            // The version was successfully parsed
            ("", Some(op), _) => op,
            ("", None, _) => {
                if strictness == Strict {
                    return Err(nom::Err::Failure(ParseConstraintError::AmbiguousVersion(
                        version_str.to_owned(),
                    )));
                } else {
                    VersionOperators::Exact(EqualityOperator::Equals)
                }
            }
            // The version ends in a wildcard pattern
            (
                version_remainder,
                Some(VersionOperators::Range(
                    RangeOperator::GreaterEquals | RangeOperator::Greater,
                )),
                Lenient,
            ) if is_star_or_star_dot_star(version_remainder) => {
                VersionOperators::Range(RangeOperator::GreaterEquals)
            }
            (
                "*" | ".*",
                Some(VersionOperators::Exact(EqualityOperator::NotEquals)),
                Lenient | Strict,
            ) => {
                // !=1.2.3.* is the only way to express a version should not start with 1.2.3 so
                // even in strict mode we allow this.
                VersionOperators::StrictRange(StrictRangeOperator::NotStartsWith)
            }
            (version_remainder, Some(op), Lenient)
                if is_star_or_star_dot_star(version_remainder) =>
            {
                // In lenient mode we simply ignore the glob.
                op
            }
            ("*" | ".*", Some(op), Strict) => {
                return Err(nom::Err::Failure(
                    ParseConstraintError::GlobVersionIncompatibleWithOperator(op),
                ));
            }
            ("*" | ".*", None, _) => VersionOperators::StrictRange(StrictRangeOperator::StartsWith),

            // Support for edge case version spec that looks like `2023.*.*`.
            (version_remainder, None, Lenient)
                if looks_like_infinite_starts_with(version_remainder) =>
            {
                VersionOperators::StrictRange(StrictRangeOperator::StartsWith)
            }

            // The version string kinda looks like a regular expression.
            (version_remainder, _, _)
                if version_str.contains('*') || version_remainder.ends_with('$') =>
            {
                return Err(nom::Err::Failure(
                    ParseConstraintError::RegexConstraintsNotSupported,
                ));
            }

            // Otherwise its just a generic error.
            _ => {
                return Err(nom::Err::Failure(ParseConstraintError::InvalidVersion(
                    ParseVersionError {
                        version: version_str.to_owned(),
                        kind: ParseVersionErrorKind::ExpectedEof,
                    },
                )));
            }
        };

        match op {
            VersionOperators::Range(r) => Ok((rest, Constraint::Comparison(r, version))),
            VersionOperators::Exact(e) => Ok((rest, Constraint::Exact(e, version))),
            VersionOperators::StrictRange(s) => {
                Ok((rest, Constraint::StrictComparison(s, version)))
            }
        }
    }
}

/// Returns true if the input looks like a version constraint with repeated
/// starts with pattern. E.g: `.*.*`
///
/// This is an edge case found in the anaconda main repodata as `mkl 2023.*.*`.
pub(crate) fn looks_like_infinite_starts_with(input: &str) -> bool {
    let mut input = input.strip_suffix('.').unwrap_or(input);
    while !input.is_empty() {
        match input.strip_suffix(".*") {
            Some("") => {
                // If we were able to continuously strip the `.*` pattern,
                // then we found a match.
                return true;
            }
            Some(rest) => {
                input = rest;
            }
            None => return false,
        }
    }

    false
}

/// Returns true if the input contains a glob that is not part of a trailing
/// wildcard pattern. E.g. `*3.1` and `1.*.3` do, but `3.1*`, `3.1.*` and
/// `2023.*.*` don't.
fn contains_non_trailing_glob(input: &str) -> bool {
    let Some(first_glob) = input.find('*') else {
        return false;
    };

    // Everything from the first glob onwards must consist of globs only, e.g `*`,
    // `.*` or `.*.*` (and possibly a trailing `.`, see `looks_like_infinite_starts_with`).
    let tail = &input[first_glob..];
    let tail = tail.strip_suffix('.').unwrap_or(tail);
    !tail.split('.').all(|segment| segment == "*")
}

/// Returns true if the input is `*` or a sequence of `.*`.
pub(crate) fn is_star_or_star_dot_star(input: &str) -> bool {
    if input == "*" {
        return true;
    }
    let mut input = input;
    while let Some(rest) = input.strip_suffix(".*") {
        input = rest;
    }
    input.is_empty()
}

/// Parses a version constraint.
pub(crate) fn constraint_parser(
    strictness: ParseStrictness,
) -> impl FnMut(&str) -> IResult<&str, Constraint, ParseConstraintError> {
    move |input| {
        alt((
            regex_constraint_parser(strictness),
            any_constraint_parser(strictness),
            logical_constraint_parser(strictness),
        ))
        .parse(input)
    }
}

/// Collapses a group, flattening nested groups of the same operator. A lone
/// element is returned directly so single constraints don't allocate a group.
fn flatten_version_specs(operator: LogicalOperator, args: Vec<VersionSpec>) -> VersionSpec {
    if args.len() == 1 {
        args.into_iter().next().unwrap()
    } else {
        let mut result = Vec::with_capacity(args.len());
        for spec in args {
            match spec {
                VersionSpec::Group(op, others) if op == operator => result.extend(others),
                spec => result.push(spec),
            }
        }
        VersionSpec::Group(operator, result)
    }
}

/// Parses a standalone `*` (and the legacy `*.*`) into [`VersionSpec::Any`], even in
/// strict mode. A glob that is followed by more version characters (e.g. `*3.1`) is a
/// glob pattern instead, which is left to the constraint parser.
fn any_version_spec_term(input: &str) -> IResult<&str, VersionSpec, ParseConstraintError> {
    let (rest, _) = terminated(char('*'), opt(tag(".*"))).parse(input)?;
    if rest.starts_with(is_version_character) {
        return Err(nom::Err::Error(ParseConstraintError::ExpectedVersion));
    }
    Ok((rest, VersionSpec::Any))
}

/// Parses a single term: either a parenthesized group or a constraint parsed
/// directly into a [`VersionSpec`].
fn version_spec_term(
    strictness: ParseStrictness,
    input: &str,
) -> IResult<&str, VersionSpec, ParseConstraintError> {
    alt((
        delimited(
            terminated(char('('), multispace0),
            move |i| version_spec_or_group(strictness, i),
            preceded(multispace0, char(')')),
        ),
        any_version_spec_term,
        map(constraint_parser(strictness), VersionSpec::from),
    ))
    .parse(input)
}

/// Parses one or more terms separated by `,` into an `And` group.
fn version_spec_and_group(
    strictness: ParseStrictness,
    input: &str,
) -> IResult<&str, VersionSpec, ParseConstraintError> {
    let (rest, group) = separated_list1(delimited(multispace0, char(','), multispace0), move |i| {
        version_spec_term(strictness, i)
    })
    .parse(input)?;
    Ok((rest, flatten_version_specs(LogicalOperator::And, group)))
}

/// Parses one or more `And` groups separated by `|` into an `Or` group.
fn version_spec_or_group(
    strictness: ParseStrictness,
    input: &str,
) -> IResult<&str, VersionSpec, ParseConstraintError> {
    let (rest, group) = separated_list1(delimited(multispace0, char('|'), multispace0), move |i| {
        version_spec_and_group(strictness, i)
    })
    .parse(input)?;
    Ok((rest, flatten_version_specs(LogicalOperator::Or, group)))
}

/// Parses a [`VersionSpec`], building it directly without an intermediate tree.
pub(crate) fn version_spec_parser(
    input: &str,
    strictness: ParseStrictness,
) -> Result<VersionSpec, ParseConstraintError> {
    match all_consuming(move |i| version_spec_or_group(strictness, i)).parse(input) {
        Ok((_, spec)) => Ok(spec),
        Err(nom::Err::Failure(e) | nom::Err::Error(e)) => Err(e),
        Err(_) => unreachable!("not streaming, so no other error possible"),
    }
}

#[cfg(test)]
mod test {
    use std::str::FromStr;

    use assert_matches::assert_matches;
    use insta::assert_snapshot;
    use rstest::rstest;

    use super::*;
    use crate::{Version, VersionSpec};

    #[test]
    fn test_operator_parser() {
        assert_eq!(
            operator_parser(">3.1"),
            Ok(("3.1", VersionOperators::Range(RangeOperator::Greater)))
        );
        assert_eq!(
            operator_parser(">=3.1"),
            Ok(("3.1", VersionOperators::Range(RangeOperator::GreaterEquals)))
        );
        assert_eq!(
            operator_parser("<3.1"),
            Ok(("3.1", VersionOperators::Range(RangeOperator::Less)))
        );
        assert_eq!(
            operator_parser("<=3.1"),
            Ok(("3.1", VersionOperators::Range(RangeOperator::LessEquals)))
        );
        assert_eq!(
            operator_parser("==3.1"),
            Ok(("3.1", VersionOperators::Exact(EqualityOperator::Equals)))
        );
        assert_eq!(
            operator_parser("!=3.1"),
            Ok(("3.1", VersionOperators::Exact(EqualityOperator::NotEquals)))
        );
        assert_eq!(
            operator_parser("=3.1"),
            Ok((
                "3.1",
                VersionOperators::StrictRange(StrictRangeOperator::StartsWith)
            ))
        );
        assert_eq!(
            operator_parser("~=3.1"),
            Ok((
                "3.1",
                VersionOperators::StrictRange(StrictRangeOperator::Compatible)
            ))
        );

        assert_eq!(
            operator_parser("<==>3.1"),
            Err(nom::Err::Failure(
                ParseVersionOperatorError::InvalidOperator("<==>")
            ))
        );
        assert_eq!(
            operator_parser("3.1"),
            Err(nom::Err::Error(ParseVersionOperatorError::ExpectedOperator))
        );
    }

    #[rstest]
    fn parse_regex(#[values(Lenient, Strict)] strictness: ParseStrictness) {
        assert_eq!(
            regex_constraint_parser(strictness)("^.*"),
            Err(nom::Err::Failure(ParseConstraintError::UnterminatedRegex))
        );
        assert_eq!(
            regex_constraint_parser(strictness)("^"),
            Err(nom::Err::Failure(ParseConstraintError::UnterminatedRegex))
        );
        assert_eq!(
            regex_constraint_parser(strictness)("^$"),
            Err(nom::Err::Failure(
                ParseConstraintError::RegexConstraintsNotSupported
            ))
        );
        assert_eq!(
            regex_constraint_parser(strictness)("^1.2.3$"),
            Err(nom::Err::Failure(
                ParseConstraintError::RegexConstraintsNotSupported
            ))
        );
    }

    #[rstest]
    fn parse_logical_constraint(#[values(Lenient, Strict)] strictness: ParseStrictness) {
        assert_eq!(
            logical_constraint_parser(strictness)("==3.1"),
            Ok((
                "",
                Constraint::Exact(EqualityOperator::Equals, Version::from_str("3.1").unwrap())
            ))
        );

        assert_eq!(
            logical_constraint_parser(strictness)(">3.1"),
            Ok((
                "",
                Constraint::Comparison(RangeOperator::Greater, Version::from_str("3.1").unwrap())
            ))
        );

        assert_eq!(
            logical_constraint_parser(strictness)("3.1*"),
            Ok((
                "",
                Constraint::StrictComparison(
                    StrictRangeOperator::StartsWith,
                    Version::from_str("3.1").unwrap(),
                )
            ))
        );

        assert_eq!(
            logical_constraint_parser(strictness)("3.1.*"),
            Ok((
                "",
                Constraint::StrictComparison(
                    StrictRangeOperator::StartsWith,
                    Version::from_str("3.1").unwrap(),
                )
            ))
        );

        assert_eq!(
            logical_constraint_parser(strictness)("~=3.1"),
            Ok((
                "",
                Constraint::StrictComparison(
                    StrictRangeOperator::Compatible,
                    Version::from_str("3.1").unwrap(),
                )
            ))
        );
    }

    #[test]
    fn parse_logical_constraint_lenient() {
        assert_eq!(
            logical_constraint_parser(Lenient)(">=3.1*"),
            Ok((
                "",
                Constraint::Comparison(
                    RangeOperator::GreaterEquals,
                    Version::from_str("3.1").unwrap(),
                )
            ))
        );
        assert_matches!(
            logical_constraint_parser(Strict)(">=3.1*"),
            Err(nom::Err::Failure(
                ParseConstraintError::GlobVersionIncompatibleWithOperator(_)
            ))
        );
    }

    #[rstest]
    fn parse_regex_constraint(#[values(Lenient, Strict)] strictness: ParseStrictness) {
        // Regular expressions
        assert_eq!(
            constraint_parser(strictness)("^1.2.3$"),
            Err(nom::Err::Failure(
                ParseConstraintError::RegexConstraintsNotSupported
            ))
        );
        assert_eq!(
            constraint_parser(strictness)("^1.2.3"),
            Err(nom::Err::Failure(ParseConstraintError::UnterminatedRegex))
        );

        // Any constraints
        assert_eq!(
            constraint_parser(strictness)("*"),
            Ok(("", Constraint::Any))
        );
    }

    #[rstest]
    fn parse_non_trailing_glob_constraint(#[values(Lenient, Strict)] strictness: ParseStrictness) {
        // A glob that is not trailing the version (e.g. `*3.1`) is a glob pattern that
        // conda turns into a regular expression, which is not supported here.
        assert_eq!(
            constraint_parser(strictness)("*3.1"),
            Err(nom::Err::Failure(
                ParseConstraintError::RegexConstraintsNotSupported
            ))
        );
        assert_eq!(
            constraint_parser(strictness)("1.*.3"),
            Err(nom::Err::Failure(
                ParseConstraintError::RegexConstraintsNotSupported
            ))
        );
    }

    #[test]
    fn test_contains_non_trailing_glob() {
        assert!(contains_non_trailing_glob("*3.1"));
        assert!(contains_non_trailing_glob("1.*.3"));
        assert!(contains_non_trailing_glob("1.*a"));

        assert!(!contains_non_trailing_glob("3.1"));
        assert!(!contains_non_trailing_glob("3.1*"));
        assert!(!contains_non_trailing_glob("3.1.*"));
        assert!(!contains_non_trailing_glob("2023.*.*"));
        assert!(!contains_non_trailing_glob("0.2.18.*."));
    }

    #[rstest]
    fn parse_any_constraint(#[values(Lenient, Strict)] strictness: ParseStrictness) {
        assert_eq!(
            constraint_parser(strictness)("*"),
            Ok(("", Constraint::Any))
        );
    }

    #[test]
    fn parse_any_constraint_lenient() {
        assert_eq!(constraint_parser(Lenient)("*.*"), Ok(("", Constraint::Any)));
        assert_matches!(
            constraint_parser(Strict)("*.*"),
            Err(nom::Err::Failure(ParseConstraintError::InvalidGlob))
        );
    }

    #[test]
    fn pixi_issue_278() {
        assert!(VersionSpec::from_str("=1.8.1+g6b29558", Strict).is_ok());
    }

    #[test]
    fn test_exact_strict() {
        assert!(VersionSpec::from_str("==3.1", Strict).is_ok());
        assert!(VersionSpec::from_str("3.1", Strict).is_err());
        assert_snapshot!(VersionSpec::from_str("1.2.3", Strict).unwrap_err());
    }

    #[test]
    fn test_looks_like_infinite_starts_with() {
        assert!(looks_like_infinite_starts_with(".*"));
        assert!(looks_like_infinite_starts_with(".*.*"));
        assert!(looks_like_infinite_starts_with(".*."));
        assert!(!looks_like_infinite_starts_with("."));
        assert!(!looks_like_infinite_starts_with(".0.*"));
        assert!(!looks_like_infinite_starts_with(""));
        assert!(!looks_like_infinite_starts_with(""));
        assert!(!looks_like_infinite_starts_with(".* .*"));
    }
}
