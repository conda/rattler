//! Tests for V3 package variant flags.

use super::helpers::{PackageBuilder, SolverCase, run_solver_cases};
#[cfg(feature = "libsolv_c")]
use rattler_conda_types::{MatchSpec, MatchSpecCondition, ParseMatchSpecOptions, RepodataRevision};
use rattler_conda_types::{ParseMatchSpecError, StringMatcher};
use rattler_solve::{
    ChannelPriority, FlagPreference, SolveError, SolveStrategy, SolverImpl, SolverTask,
};

pub(super) fn solve_flags_select_matching_variant<T: SolverImpl + Default>() {
    let cpu_pkg = PackageBuilder::new("torch")
        .version("1.0.0")
        .build_string("cpu_0")
        .flags(["cpu", "blas:openblas"])
        .build();
    let cuda_pkg = PackageBuilder::new("torch")
        .version("1.0.0")
        .build_string("cuda_0")
        .flags(["cuda", "blas:mkl"])
        .build();

    run_solver_cases::<T>(&[
        SolverCase::new("flags select exact and globbed variant")
            .repository(vec![cpu_pkg.clone(), cuda_pkg.clone()])
            .specs(["torch[flags=[cuda, blas:*]]"])
            .expect_present([&cuda_pkg])
            .expect_absent([&cpu_pkg]),
        SolverCase::new("flags can select another variant")
            .repository(vec![cpu_pkg.clone(), cuda_pkg.clone()])
            .specs(["torch[flags=[blas:openblas]]"])
            .expect_present([&cpu_pkg])
            .expect_absent([&cuda_pkg]),
    ]);
}

pub(super) fn solve_dependency_flags_select_matching_variant<T: SolverImpl + Default>() {
    let openblas = PackageBuilder::new("blas-provider")
        .version("1.0.0")
        .build_string("openblas_0")
        .flags(["blas:openblas"])
        .build();
    let mkl = PackageBuilder::new("blas-provider")
        .version("1.0.0")
        .build_string("mkl_0")
        .flags(["blas:mkl"])
        .build();
    let consumer = PackageBuilder::new("consumer")
        .version("1.0.0")
        .depends(["blas-provider[flags=[blas:mkl]]"])
        .build();

    run_solver_cases::<T>(
        &[SolverCase::new("dependency flags select matching provider")
            .repository(vec![consumer.clone(), openblas.clone(), mkl.clone()])
            .specs(["consumer"])
            .expect_present([&consumer, &mkl])
            .expect_absent([&openblas])],
    );
}

fn prefer(flag: &str) -> FlagPreference {
    FlagPreference::Prefer(flag.parse::<StringMatcher>().unwrap())
}

fn avoid(flag: &str) -> FlagPreference {
    FlagPreference::Avoid(flag.parse::<StringMatcher>().unwrap())
}

pub(super) fn solve_flag_preferences_order_variants<T: SolverImpl + Default>() {
    // The release build has the higher build number, so it wins by default.
    let release = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("release_1")
        .build_number(1)
        .flags(["release"])
        .build();
    let debug = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("debug_0")
        .build_number(0)
        .flags(["debug"])
        .build();
    let debug_cuda = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("debug_cuda_0")
        .build_number(0)
        .flags(["debug", "cuda"])
        .build();
    let newer_release = PackageBuilder::new("foo")
        .version("2.0.0")
        .build_string("release_0")
        .flags(["release"])
        .build();
    let newer_debug = PackageBuilder::new("foo")
        .version("2.0.0")
        .build_string("debug_0")
        .flags(["debug"])
        .build();
    let consumer = PackageBuilder::new("consumer")
        .version("1.0.0")
        .depends(["foo[flags=[release]]"])
        .build();

    run_solver_cases::<T>(&[
        SolverCase::new("without preferences the highest build number wins")
            .repository(vec![release.clone(), debug.clone()])
            .specs(["foo"])
            .expect_present([&release])
            .expect_absent([&debug]),
        SolverCase::new("a preferred flag outranks the build number")
            .repository(vec![release.clone(), debug.clone()])
            .specs(["foo"])
            .flag_preferences([prefer("debug")])
            .expect_present([&debug])
            .expect_absent([&release]),
        SolverCase::new("an avoided flag loses to a lower build number")
            .repository(vec![release.clone(), debug.clone()])
            .specs(["foo"])
            .flag_preferences([avoid("release")])
            .expect_present([&debug])
            .expect_absent([&release]),
        SolverCase::new("earlier preferences take precedence")
            .repository(vec![release.clone(), debug.clone(), debug_cuda.clone()])
            .specs(["foo"])
            .flag_preferences([prefer("debug"), avoid("cuda")])
            .expect_present([&debug])
            .expect_absent([&release, &debug_cuda]),
        SolverCase::new("a later preference still decides among the rest")
            .repository(vec![release.clone(), debug.clone(), debug_cuda.clone()])
            .specs(["foo"])
            .flag_preferences([prefer("debug"), prefer("cuda")])
            .expect_present([&debug_cuda])
            .expect_absent([&release, &debug]),
        SolverCase::new("a higher version wins over a preferred flag")
            .repository(vec![debug.clone(), newer_release.clone()])
            .specs(["foo"])
            .flag_preferences([prefer("debug")])
            .expect_present([&newer_release])
            .expect_absent([&debug]),
        SolverCase::new("a preference falls back when a spec requires another flag")
            .repository(vec![consumer.clone(), release.clone(), debug.clone()])
            .specs(["consumer"])
            .flag_preferences([prefer("debug")])
            .expect_present([&consumer, &release])
            .expect_absent([&debug]),
        SolverCase::new("a locked variant stays favored over a preferred flag")
            .repository(vec![release.clone(), debug.clone()])
            .locked_packages([release.clone()])
            .specs(["foo"])
            .flag_preferences([prefer("debug")])
            .expect_present([&release])
            .expect_absent([&debug]),
        SolverCase::new("the lowest version still wins over a preferred flag")
            .repository(vec![release.clone(), newer_debug.clone()])
            .specs(["foo"])
            .strategy(SolveStrategy::LowestVersion)
            .flag_preferences([prefer("debug")])
            .expect_present([&release])
            .expect_absent([&newer_debug]),
        SolverCase::new("a preference breaks a tie under the lowest version strategy")
            .repository(vec![release.clone(), debug.clone(), newer_release.clone()])
            .specs(["foo"])
            .strategy(SolveStrategy::LowestVersion)
            .flag_preferences([prefer("debug")])
            .expect_present([&debug])
            .expect_absent([&release, &newer_release]),
    ]);

    // Preferences match flags like `[flags=[...]]` does, including globs.
    let mkl = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("mkl_1")
        .build_number(1)
        .flags(["blas:mkl"])
        .build();
    let openblas = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("openblas_0")
        .build_number(0)
        .flags(["blas:openblas"])
        .build();
    let plain = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("plain_0")
        .build_number(0)
        .build();
    let plain_newer_build = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("plain_2")
        .build_number(2)
        .build();
    run_solver_cases::<T>(&[
        SolverCase::new("an avoided glob matches any value of a flag")
            .repository(vec![mkl.clone(), openblas.clone(), plain.clone()])
            .specs(["foo"])
            .flag_preferences([avoid("blas:*")])
            .expect_present([&plain])
            .expect_absent([&mkl, &openblas]),
        SolverCase::new("a preferred glob outranks the build number")
            .repository(vec![
                mkl.clone(),
                openblas.clone(),
                plain.clone(),
                plain_newer_build.clone(),
            ])
            .specs(["foo"])
            .flag_preferences([prefer("blas:*")])
            .expect_present([&mkl])
            .expect_absent([&openblas, &plain, &plain_newer_build]),
        SolverCase::new("an exact preference outranks a later glob")
            .repository(vec![mkl.clone(), openblas.clone(), plain.clone()])
            .specs(["foo"])
            .flag_preferences([prefer("blas:openblas"), avoid("blas:*")])
            .expect_present([&openblas])
            .expect_absent([&mkl, &plain]),
    ]);

    // A preference only reorders variants within one channel; it never pulls
    // a variant from a lower-priority channel.
    let release_high = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("release_0")
        .flags(["release"])
        .channel("high")
        .build();
    let debug_low = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("debug_0")
        .flags(["debug"])
        .channel("low")
        .build();
    run_solver_cases::<T>(&[
        SolverCase::new("flexible channel priority outranks a preferred flag")
            .repository(vec![release_high.clone()])
            .repository(vec![debug_low.clone()])
            .channel_priority(ChannelPriority::Flexible)
            .specs(["foo"])
            .flag_preferences([prefer("debug")])
            .expect_present([&release_high])
            .expect_absent([&debug_low]),
        SolverCase::new("version-first channel priority outranks a preferred flag")
            .repository(vec![release_high.clone()])
            .repository(vec![debug_low.clone()])
            .channel_priority(ChannelPriority::VersionFirst)
            .specs(["foo"])
            .flag_preferences([prefer("debug")])
            .expect_present([&release_high])
            .expect_absent([&debug_low]),
        SolverCase::new("disabled channel priority lets the preference decide")
            .repository(vec![release_high.clone()])
            .repository(vec![debug_low.clone()])
            .channel_priority(ChannelPriority::Disabled)
            .specs(["foo"])
            .flag_preferences([prefer("debug")])
            .expect_present([&debug_low])
            .expect_absent([&release_high]),
    ]);

    // Preferences apply wherever a variant is chosen, not only to the specs.
    let consumer = PackageBuilder::new("consumer")
        .version("1.0.0")
        .depends(["foo"])
        .build();
    let bar1 = PackageBuilder::new("bar").version("1.0.0").build();
    let bar2 = PackageBuilder::new("bar").version("2.0.0").build();
    let debug_bar1 = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("debug_0")
        .flags(["debug"])
        .depends(["bar 1.*"])
        .build();
    let release_bar2 = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("release_0")
        .flags(["release"])
        .depends(["bar 2.*"])
        .build();
    let debug_extra = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("debug_0")
        .flags(["debug"])
        .extra_depends("x", ["bar"])
        .build();
    let release_extra = PackageBuilder::new("foo")
        .version("1.0.0")
        .build_string("release_1")
        .build_number(1)
        .flags(["release"])
        .extra_depends("x", ["bar"])
        .build();
    let mut debug_tracked = debug.clone();
    debug_tracked.package_record.track_features = vec!["debug".to_string()];
    run_solver_cases::<T>(&[
        SolverCase::new("a preference applies to a transitive dependency")
            .repository(vec![consumer.clone(), release.clone(), debug.clone()])
            .specs(["consumer"])
            .flag_preferences([prefer("debug")])
            .expect_present([&consumer, &debug])
            .expect_absent([&release]),
        SolverCase::new("a preference applies to a package requested with extras")
            .repository(vec![
                debug_extra.clone(),
                release_extra.clone(),
                bar1.clone(),
            ])
            .specs(["foo[extras=[x]]"])
            .flag_preferences([prefer("debug")])
            .expect_present([&debug_extra, &bar1])
            .expect_absent([&release_extra]),
        SolverCase::new("without preferences newer dependencies break the tie")
            .repository(vec![
                debug_bar1.clone(),
                release_bar2.clone(),
                bar1.clone(),
                bar2.clone(),
            ])
            .specs(["foo"])
            .expect_present([&release_bar2, &bar2]),
        SolverCase::new("a preference outranks newer dependencies")
            .repository(vec![
                debug_bar1.clone(),
                release_bar2.clone(),
                bar1.clone(),
                bar2.clone(),
            ])
            .specs(["foo"])
            .flag_preferences([prefer("debug")])
            .expect_present([&debug_bar1, &bar1])
            .expect_absent([&release_bar2, &bar2]),
        SolverCase::new("track_features outrank a preferred flag")
            .repository(vec![debug_tracked.clone(), release.clone()])
            .specs(["foo"])
            .flag_preferences([prefer("debug")])
            .expect_present([&release])
            .expect_absent([&debug_tracked]),
    ]);
}

pub(super) fn solve_invalid_flag_preferences_are_rejected<T: SolverImpl + Default>() {
    let pkg = PackageBuilder::new("foo")
        .version("1.0.0")
        .flags(["debug"])
        .build();
    let repository = vec![pkg];
    let invalid = [
        StringMatcher::Exact("Debug".to_string()),
        StringMatcher::Exact("debug ".to_string()),
        StringMatcher::Exact("cu*da".to_string()),
        "^(debug|release)$".parse().unwrap(),
        "a:b:c".parse().unwrap(),
    ];
    for matcher in invalid {
        let text = matcher.to_string();
        let task = SolverTask {
            specs: vec!["foo".parse().unwrap()],
            flag_preferences: vec![FlagPreference::Avoid(matcher)],
            ..SolverTask::from_iter([&repository])
        };
        match T::default().solve(task).unwrap_err() {
            SolveError::ParseMatchSpecError(ParseMatchSpecError::InvalidFlagMatcher(flag)) => {
                assert_eq!(flag, text);
            }
            other => panic!("expected {text:?} to be rejected, got {other}"),
        }
    }
}

#[cfg(feature = "libsolv_c")]
pub(super) fn solve_flag_preferences_are_unsupported<T: SolverImpl + Default>() {
    let pkg = PackageBuilder::new("foo")
        .version("1.0.0")
        .flags(["debug"])
        .build();
    let repository = vec![pkg];
    let task = SolverTask {
        specs: vec![parse_v3_spec("foo")],
        flag_preferences: vec![prefer("debug")],
        ..SolverTask::from_iter([&repository])
    };

    match T::default().solve(task).unwrap_err() {
        SolveError::UnsupportedOperations(operations) => {
            assert_eq!(operations, ["flag_preferences"]);
        }
        other => panic!("expected flag preferences to be unsupported, got {other}"),
    }
}

#[cfg(feature = "libsolv_c")]
fn parse_v3_spec(spec: &str) -> MatchSpec {
    MatchSpec::from_str(
        spec,
        ParseMatchSpecOptions::lenient()
            .with_repodata_revision(RepodataRevision::V3)
            .with_conditionals(true),
    )
    .unwrap()
}

#[cfg(feature = "libsolv_c")]
fn assert_matchspec_flags_unsupported(error: SolveError) {
    match error {
        SolveError::UnsupportedOperations(operations) => {
            assert_eq!(operations, ["matchspec flags"]);
        }
        other => panic!("expected matchspec flags to be unsupported, got {other}"),
    }
}

#[cfg(feature = "libsolv_c")]
pub(super) fn solve_root_flags_are_unsupported<T: SolverImpl + Default>() {
    let pkg = PackageBuilder::new("torch")
        .version("1.0.0")
        .flags(["cuda"])
        .build();
    let repository = vec![pkg];
    let task = SolverTask {
        specs: vec![parse_v3_spec("torch[flags=[cuda]]")],
        ..SolverTask::from_iter([&repository])
    };

    let error = T::default().solve(task).unwrap_err();
    assert_matchspec_flags_unsupported(error);
}

#[cfg(feature = "libsolv_c")]
pub(super) fn solve_dependency_flags_are_unsupported<T: SolverImpl + Default>() {
    let provider = PackageBuilder::new("blas-provider")
        .version("1.0.0")
        .flags(["blas:mkl"])
        .build();
    let consumer = PackageBuilder::new("consumer")
        .version("1.0.0")
        .depends(["blas-provider[flags=[blas:mkl]]"])
        .build();
    let repository = vec![consumer, provider];
    let task = SolverTask {
        specs: vec![parse_v3_spec("consumer")],
        ..SolverTask::from_iter([&repository])
    };

    let error = T::default().solve(task).unwrap_err();
    assert_matchspec_flags_unsupported(error);
}

#[cfg(feature = "libsolv_c")]
pub(super) fn solve_condition_flags_are_unsupported<T: SolverImpl + Default>() {
    let provider = PackageBuilder::new("provider")
        .version("1.0.0")
        .flags(["cuda"])
        .build();
    let helper = PackageBuilder::new("helper").version("1.0.0").build();
    let repository = vec![helper, provider];
    let mut conditional_spec = parse_v3_spec("helper");
    conditional_spec.condition = Some(MatchSpecCondition::MatchSpec(Box::new(parse_v3_spec(
        "provider[flags=[cuda]]",
    ))));
    let task = SolverTask {
        specs: vec![conditional_spec],
        ..SolverTask::from_iter([&repository])
    };

    let error = T::default().solve(task).unwrap_err();
    assert_matchspec_flags_unsupported(error);
}
