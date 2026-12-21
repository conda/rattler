use std::{
    collections::{BTreeMap, HashMap},
    str::FromStr,
    sync::Arc,
    time::Instant,
};

use once_cell::sync::Lazy;
use rattler_conda_types::{
    Channel, ChannelConfig, GenericVirtualPackage, MatchSpec, NoArchType, PackageRecord,
    ParseMatchSpecOptions, ParseStrictness, RepoData, RepoDataRecord, SolverResult, Version,
    package::{
        ArchiveIdentifier, BuildString, CondaArchiveType, DistArchiveIdentifier, DistArchiveType,
    },
};
use rattler_repodata_gateway::sparse::{PackageFormatSelection, SparseRepoData};
use rattler_solve::{
    ChannelPriority, ExcludeNewer, SolveError, SolveStrategy, SolverImpl, SolverTask,
};
use rstest::rstest;
use url::Url;

mod channel_qualified_depends_tests;
mod conditional_tests;
mod extras_tests;
mod helpers;
mod min_age_tests;
mod multichannel_tests;
mod solver_case_tests;
mod sorting_tests;
mod strategy_tests;
mod timestamp_policy_tests;
mod variant_flags_tests;

fn channel_config() -> ChannelConfig {
    ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap())
}

fn pytorch_json_path() -> String {
    format!(
        "{}/{}",
        env!("CARGO_MANIFEST_DIR"),
        "../../test-data/channels/pytorch/linux-64/repodata.json"
    )
}

fn dummy_channel_json_path() -> String {
    format!(
        "{}/{}",
        env!("CARGO_MANIFEST_DIR"),
        "../../test-data/channels/dummy/linux-64/repodata.json"
    )
}

fn dummy_channel_with_optional_dependencies_json_path() -> String {
    format!(
        "{}/{}",
        env!("CARGO_MANIFEST_DIR"),
        "../../test-data/channels/dummy-optional-dependencies/noarch/repodata.json"
    )
}

pub(crate) fn dummy_md5_hash() -> rattler_digest::Md5Hash {
    rattler_digest::parse_digest_from_hex::<rattler_digest::Md5>("b3af409bb8423187c75e6c7f5b683908")
        .unwrap()
}

pub(crate) fn dummy_sha256_hash() -> rattler_digest::Sha256Hash {
    rattler_digest::parse_digest_from_hex::<rattler_digest::Sha256>(
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    )
    .unwrap()
}

fn read_repodata(path: &str) -> Vec<RepoDataRecord> {
    let repo_data: RepoData =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    repo_data.into_repo_data_records(&Channel::from_str("conda-forge", &channel_config()).unwrap())
}

fn read_sparse_repodata(path: &str) -> SparseRepoData {
    SparseRepoData::from_file(
        Channel::from_str("dummy", &channel_config()).unwrap(),
        "dummy".to_string(),
        path,
        None,
    )
    .unwrap()
}

fn installed_package(
    channel: &str,
    subdir: &str,
    name: &str,
    version: &str,
    build: &str,
    build_number: u64,
) -> RepoDataRecord {
    PackageBuilder::new(name)
        .channel(channel)
        .subdir(subdir)
        .version(version)
        .build_string(build)
        .build_number(build_number)
        .build()
}

#[derive(Clone)]
struct PackageBuilder {
    record: RepoDataRecord,
}

impl PackageBuilder {
    fn new(name: &str) -> Self {
        Self {
            record: RepoDataRecord {
                url: Url::from_str("http://example.com").unwrap(),
                channel: None,
                identifier: DistArchiveIdentifier {
                    identifier: ArchiveIdentifier {
                        name: name.to_string(),
                        version: "0.0.0".to_string(),
                        build_string: "h123456_0".to_string(),
                    },
                    archive_type: DistArchiveType::Conda(CondaArchiveType::Conda),
                },
                package_record: PackageRecord {
                    attestations_sha256: None,
                    name: name.parse().unwrap(),
                    version: Version::from_str("0.0.0", ParseStrictness::Strict)
                        .unwrap()
                        .into(),
                    build: "h123456_0".parse::<BuildString>().unwrap(),
                    build_number: 0,
                    subdir: "linux-64".to_string(),
                    md5: Some(dummy_md5_hash()),
                    sha256: Some(dummy_sha256_hash()),
                    size: None,
                    arch: None,
                    extra_depends: BTreeMap::new(),
                    platform: None,
                    depends: Vec::new(),
                    constrains: Vec::new(),
                    track_features: Vec::new(),
                    features: None,
                    flags: Vec::new(),
                    noarch: NoArchType::default(),
                    license: None,
                    license_family: None,
                    timestamp: None,
                    indexed_timestamp: None,
                    legacy_bz2_size: None,
                    legacy_bz2_md5: None,
                    purls: None,
                    python_site_packages_path: None,
                    run_exports: None,
                },
            },
        }
    }

    #[allow(dead_code)]
    fn depends(mut self, deps: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.record.package_record.depends = deps.into_iter().map(Into::into).collect();
        self
    }

    fn channel(mut self, channel: &str) -> Self {
        self.record.channel = Some(channel.to_string());
        self
    }

    fn subdir(mut self, subdir: &str) -> Self {
        self.record.package_record.subdir = subdir.to_string();
        self
    }

    fn version(mut self, version: &str) -> Self {
        self.record.package_record.version = Version::from_str(version, ParseStrictness::Strict)
            .unwrap()
            .into();
        self
    }

    fn build_string(mut self, build: &str) -> Self {
        self.record.package_record.build = BuildString::new_unchecked(build);
        self
    }

    fn build_number(mut self, build_number: u64) -> Self {
        self.record.package_record.build_number = build_number;
        self
    }

    fn build(self) -> RepoDataRecord {
        self.record
    }
}

impl From<PackageBuilder> for RepoDataRecord {
    fn from(builder: PackageBuilder) -> Self {
        builder.build()
    }
}

fn solve_real_world<T: SolverImpl + Default>(specs: Vec<&str>) -> Vec<String> {
    let specs = specs
        .iter()
        .map(|s| MatchSpec::from_str(s, ParseStrictness::Lenient).unwrap())
        .collect::<Vec<_>>();

    let sparse_repo_data = read_real_world_repo_data();

    let names = specs.iter().filter_map(|s| s.name.clone().into_exact());
    let available_packages = SparseRepoData::load_records_recursive(
        sparse_repo_data,
        names,
        None,
        PackageFormatSelection::default(),
    )
    .unwrap();

    let solver_task = SolverTask {
        specs: specs.clone(),
        ..SolverTask::from_iter(&available_packages)
    };

    let pkgs1 = match T::default().solve(solver_task) {
        Ok(result) => result.records,
        Err(e) => panic!("{e}"),
    };

    let extract_pkgs = |records: Vec<RepoDataRecord>| {
        let mut pkgs = records
            .into_iter()
            .map(|pkg| {
                let name = pkg.package_record.name.as_normalized();
                let version = &pkg.package_record.version;
                let build = &pkg.package_record.build;
                if build.is_empty() {
                    format!("{name} {version}")
                } else {
                    format!("{name} {version} {build}")
                }
            })
            .collect::<Vec<_>>();

        // The order of packages is nondeterministic, so we sort them to ensure we can
        // compare them to a previous run
        pkgs.sort();
        pkgs
    };

    extract_pkgs(pkgs1)
}

fn read_real_world_repo_data() -> &'static Vec<SparseRepoData> {
    static REPO_DATA: Lazy<Vec<SparseRepoData>> = Lazy::new(|| {
        let json_file = tools::fetch_test_conda_forge_repodata("linux-64")
            .expect("Failed to fetch linux-64 repodata");
        let json_file_noarch = tools::fetch_test_conda_forge_repodata("noarch")
            .expect("Failed to fetch noarch repodata");

        vec![
            read_sparse_repodata(json_file.to_str().unwrap()),
            read_sparse_repodata(json_file_noarch.to_str().unwrap()),
        ]
    });

    &REPO_DATA
}

fn read_pytorch_sparse_repo_data() -> &'static SparseRepoData {
    static REPO_DATA: Lazy<SparseRepoData> = Lazy::new(|| {
        let pytorch = pytorch_json_path();
        SparseRepoData::from_file(
            Channel::from_str("pytorch", &channel_config()).unwrap(),
            "pytorch".to_string(),
            pytorch,
            None,
        )
        .unwrap()
    });

    &REPO_DATA
}

fn read_conda_forge_sparse_repo_data() -> &'static SparseRepoData {
    static REPO_DATA: Lazy<SparseRepoData> = Lazy::new(|| {
        let conda_forge = tools::fetch_test_conda_forge_repodata("linux-64")
            .expect("Failed to fetch linux-64 repodata");
        SparseRepoData::from_file(
            Channel::from_str("conda-forge", &channel_config()).unwrap(),
            "conda-forge".to_string(),
            &conda_forge,
            None,
        )
        .unwrap()
    });
    &REPO_DATA
}
fn duplicate_test_record(filename: &str) -> RepoDataRecord {
    let identifier = DistArchiveIdentifier::try_from_filename(filename).unwrap();
    RepoDataRecord {
        package_record: PackageRecord {
            subdir: "noarch".into(),
            sha256: Some(
                rattler_digest::compute_bytes_digest::<rattler_digest::Sha256>(b"original"),
            ),
            ..PackageRecord::new(
                identifier.identifier.name.parse().unwrap(),
                identifier.identifier.version.parse::<Version>().unwrap(),
                identifier.identifier.build_string.parse().unwrap(),
            )
        },
        identifier,
        url: Url::parse(&format!("https://example.com/noarch/{filename}")).unwrap(),
        channel: Some("https://example.com".into()),
    }
}

macro_rules! solver_backend_tests {
    ($T:path) => {
        use itertools::Itertools;
        use jiff::Timestamp;

        #[test]
        fn test_solve_quetz() {
            insta::assert_yaml_snapshot!(solve_real_world::<$T>(vec!["quetz",]));
        }

        #[test]
        fn test_solve_xtensor_xsimd() {
            insta::assert_yaml_snapshot!(solve_real_world::<$T>(vec!["xtensor", "xsimd",]));
        }

        #[test]
        fn test_solve_tensorflow() {
            insta::assert_yaml_snapshot!(solve_real_world::<$T>(vec!["tensorflow"]));
        }

        #[test]
        fn test_solve_tensorboard() {
            insta::assert_yaml_snapshot!(solve_real_world::<$T>(vec![
                "tensorboard=2.1.1",
                "grpc-cpp=1.39.1"
            ]));
        }

        #[test]
        fn test_solve_python() {
            insta::assert_yaml_snapshot!(solve_real_world::<$T>(vec!["python=3.9"]));
        }

        #[test]
        fn test_solve_python_numpy() {
            insta::assert_yaml_snapshot!(solve_real_world::<$T>(vec![
                "numpy==1.23.2",
                "scipy==1.8.1",
                "python=3.9.*"
            ]));
        }

        #[test]
        fn channel_priority_flexible_prefers_first_channel() {
            let repodata = vec![
                super::read_conda_forge_sparse_repo_data(),
                super::read_pytorch_sparse_repo_data(),
            ];
            super::solve_to_get_channel_of_spec::<$T>(
                "pytorch-cpu",
                "https://conda.anaconda.org/conda-forge/",
                repodata,
                super::ChannelPriority::Flexible,
            );
        }

        #[test]
        fn channel_priority_flexible_falls_back() {
            let repodata = vec![
                super::read_conda_forge_sparse_repo_data(),
                super::read_pytorch_sparse_repo_data(),
            ];
            super::solve_to_get_channel_of_spec::<$T>(
                "pytorch-cpu=0.4.1=py36_cpu_1",
                "https://conda.anaconda.org/pytorch/",
                repodata,
                super::ChannelPriority::Flexible,
            );
        }

        #[test]
        fn channel_priority_flexible_dependency_driven_fall_back() {
            super::execute_dependency_driven_fall_back_test::<$T>();
        }

        #[test]
        fn test_solve_with_error() {
            let result = solve::<$T>(
                &[dummy_channel_json_path()],
                SimpleSolveTask {
                    specs: &["foobar >=2", "bors >= 2"],
                    ..SimpleSolveTask::default()
                },
            );

            assert!(result.is_err());

            let err = result.err().unwrap();
            insta::assert_snapshot!(err);
        }

        #[test]
        fn test_solve_dummy_repo_install_non_existent() {
            let result = solve::<$T>(
                &[dummy_channel_json_path()],
                SimpleSolveTask {
                    specs: &["asdfasdf", "foo<4"],
                    ..SimpleSolveTask::default()
                },
            );

            assert!(result.is_err());

            let err = result.err().unwrap();
            insta::assert_debug_snapshot!(err);
        }

        #[test]
        fn test_solve_dummy_repo_missing_virtual_package() {
            let result = solve::<$T>(
                &[dummy_channel_json_path()],
                SimpleSolveTask {
                    specs: &["bar"],
                    ..SimpleSolveTask::default()
                },
            );

            assert!(matches!(result.err(), Some(SolveError::Unsolvable(_))));
        }

        #[test]
        fn test_solve_dummy_repo_with_virtual_package() {
            let pkgs = solve::<$T>(
                &[dummy_channel_json_path()],
                SimpleSolveTask {
                    specs: &["bar"],
                    virtual_packages: vec![GenericVirtualPackage {
                        name: rattler_conda_types::PackageName::new_unchecked("__unix"),
                        version: Version::from_str("0", ParseStrictness::Strict).unwrap(),
                        build_string: "0".parse::<BuildString>().unwrap(),
                    }],
                    ..SimpleSolveTask::default()
                },
            )
            .unwrap();

            assert_eq!(pkgs.records.len(), 1);

            let info = &pkgs.records[0];
            assert_eq!("bar", info.package_record.name.as_normalized());
            assert_eq!("1.2.3", &info.package_record.version.to_string());
        }

        #[test]
        fn test_solve_dummy_repo_install_new() {
            let pkgs = solve::<$T>(
                &[dummy_channel_json_path()],
                SimpleSolveTask {
                    specs: &["foo<4"],
                    ..SimpleSolveTask::default()
                },
            )
            .unwrap();

            assert_eq!(1, pkgs.records.len());
            let info = &pkgs.records[0];

            assert_eq!(
                "foo-3.0.2-py36h1af98f8_3.conda",
                info.identifier.to_string()
            );
            assert_eq!(
                "https://conda.anaconda.org/conda-forge/linux-64/foo-3.0.2-py36h1af98f8_3.conda",
                info.url.to_string()
            );
            assert_eq!(
                Some("https://conda.anaconda.org/conda-forge/"),
                info.channel.as_deref()
            );
            assert_eq!("foo", info.package_record.name.as_normalized());
            assert_eq!("linux-64", info.package_record.subdir);
            assert_eq!("3.0.2", info.package_record.version.to_string());
            assert_eq!("py36h1af98f8_3", info.package_record.build.as_str());
            assert_eq!(3, info.package_record.build_number);
            assert_eq!(
                rattler_digest::parse_digest_from_hex::<rattler_digest::Sha256>(
                    "67a63bec3fd3205170eaad532d487595b8aaceb9814d13c6858d7bac3ef24cd4"
                )
                .as_ref()
                .unwrap(),
                info.package_record.sha256.as_ref().unwrap()
            );
            assert_eq!(
                rattler_digest::parse_digest_from_hex::<rattler_digest::Md5>(
                    "fb731d9290f0bcbf3a054665f33ec94f"
                )
                .as_ref()
                .unwrap(),
                info.package_record.md5.as_ref().unwrap()
            );
        }

        #[test]
        fn test_solve_dummy_repo_prefers_conda_package() {
            // There following package is provided as .tar.bz and as .conda in repodata.json
            let match_spec = "foo=3.0.2=py36h1af98f8_1";

            let operations = solve::<$T>(
                &[dummy_channel_json_path()],
                SimpleSolveTask {
                    specs: &[match_spec],
                    ..SimpleSolveTask::default()
                },
            )
            .unwrap();

            // The .conda entry is selected for installing
            assert_eq!(operations.records.len(), 1);
            assert_eq!(
                operations.records[0].identifier.to_string(),
                "foo-3.0.2-py36h1af98f8_1.conda"
            );
        }

        #[test]
        fn test_min_age_filters_new_packages() {
            crate::min_age_tests::solve_min_age_filters_new_packages::<$T>();
        }

        #[test]
        fn test_min_age_with_package_override() {
            crate::min_age_tests::solve_min_age_with_package_override::<$T>();
        }

        #[test]
        fn test_min_age_with_dependencies() {
            crate::min_age_tests::solve_min_age_with_dependencies::<$T>();
        }

        #[test]
        fn test_min_age_package_override_dependency() {
            crate::min_age_tests::solve_min_age_package_override_dependency::<$T>();
        }

        #[test]
        fn test_min_age_excludes_unknown_timestamp() {
            crate::min_age_tests::solve_min_age_excludes_unknown_timestamp::<$T>();
        }

        #[test]
        fn test_min_age_allow_missing_timestamps() {
            crate::min_age_tests::solve_min_age_allow_missing_timestamps::<$T>();
        }

        #[test]
        fn test_min_age_package_override_no_timestamp() {
            crate::min_age_tests::solve_min_age_package_override_no_timestamp::<$T>();
        }

        #[test]
        fn test_min_age_per_channel() {
            crate::min_age_tests::solve_min_age_per_channel::<$T>();
        }

        #[test]
        fn test_min_age_exemption() {
            crate::min_age_tests::solve_min_age_exemption::<$T>();
        }

        #[test]
        fn test_min_age_exemption_build() {
            crate::min_age_tests::solve_min_age_exemption_build::<$T>();
        }

        #[test]
        fn test_min_age_exemption_until() {
            crate::min_age_tests::solve_min_age_exemption_until::<$T>();
        }

        #[test]
        fn test_min_age_exemption_until_combined() {
            crate::min_age_tests::solve_min_age_exemption_until_combined::<$T>();
        }

        #[test]
        fn test_min_age_exemption_not_transitive() {
            crate::min_age_tests::solve_min_age_exemption_not_transitive::<$T>();
        }

        #[test]
        fn test_min_age_exemption_no_timestamp() {
            crate::min_age_tests::solve_min_age_exemption_no_timestamp::<$T>();
        }

        #[test]
        fn test_min_age_exemption_channel() {
            crate::min_age_tests::solve_min_age_exemption_channel::<$T>();
        }

        #[test]
        fn test_min_age_exemption_subdir_and_file_name() {
            crate::min_age_tests::solve_min_age_exemption_subdir_and_file_name::<$T>();
        }

        #[test]
        fn resolvo_issue_188() {
            crate::solver_case_tests::resolvo_issue_188::<$T>();
        }

        #[test]
        fn test_identical_duplicate_records() {
            use rattler_conda_types::MatchSpec;
            use rattler_solve::{SolverImpl, SolverTask};
            for filename in [
                "duplicate-probe-1.0-0.conda",
                "duplicate_probe-1.0-py3-none-any.whl",
            ] {
                let record = super::duplicate_test_record(filename);
                let records = vec![record.clone(), record.clone(), record.clone()];
                let task = SolverTask {
                    specs: vec![
                        MatchSpec::from_str(
                            record.package_record.name.as_normalized(),
                            ParseStrictness::Strict,
                        )
                        .unwrap(),
                    ],
                    ..SolverTask::from_iter([&records])
                };
                let result = <$T>::default().solve(task).unwrap();
                assert_eq!(result.records, vec![record]);
            }
        }

        #[test]
        fn test_conflicting_duplicate_records() {
            use rattler_solve::{SolverImpl, SolverTask};
            for filename in [
                "duplicate-probe-1.0-0.conda",
                "duplicate_probe-1.0-py3-none-any.whl",
            ] {
                let original = super::duplicate_test_record(filename);
                for field in ["dependencies", "checksum", "url", "channel"] {
                    let mut conflicting = original.clone();
                    match field {
                        "dependencies" => conflicting
                            .package_record
                            .depends
                            .push("different-dependency".into()),
                        "checksum" => {
                            conflicting.package_record.sha256 = Some(
                                rattler_digest::compute_bytes_digest::<rattler_digest::Sha256>(
                                    b"different",
                                ),
                            )
                        }
                        "url" => conflicting.url = "https://other.example/package".parse().unwrap(),
                        "channel" => conflicting.channel = Some("https://other.example".into()),
                        _ => unreachable!(),
                    }
                    for records in [
                        vec![original.clone(), conflicting.clone()],
                        vec![conflicting.clone(), original.clone()],
                    ] {
                        let result = <$T>::default().solve(SolverTask::from_iter([&records]));
                        assert!(
                            matches!(&result, Err(SolveError::DuplicateRecords(_))),
                            "expected duplicate conflict for {field}: {result:?}"
                        );
                    }
                }
            }
        }

        #[test]
        fn test_identical_duplicates_preserve_archive_preference() {
            use rattler_conda_types::MatchSpec;
            use rattler_solve::{SolverImpl, SolverTask};
            let conda = super::duplicate_test_record("duplicate-probe-1.0-0.conda");
            let tar = super::duplicate_test_record("duplicate-probe-1.0-0.tar.bz2");
            for records in [
                vec![tar.clone(), conda.clone(), conda.clone()],
                vec![conda.clone(), tar, conda.clone()],
            ] {
                let task = SolverTask {
                    specs: vec![
                        MatchSpec::from_str("duplicate-probe", ParseStrictness::Strict).unwrap(),
                    ],
                    ..SolverTask::from_iter([&records])
                };
                let result = <$T>::default().solve(task).unwrap();
                assert_eq!(result.records, vec![conda.clone()]);
            }
        }

        #[test]
        fn test_virtual_package_constrains() {
            // This tests that a package that has a constrains on a virtual package is
            // properly restricted.
            let result = solve::<$T>(
                &[dummy_channel_json_path()],
                SimpleSolveTask {
                    specs: &["cuda-version"],
                    virtual_packages: vec![GenericVirtualPackage {
                        name: "__cuda".parse().unwrap(),
                        version: Version::from_str("1", ParseStrictness::Strict).unwrap(),
                        build_string: "0".parse::<BuildString>().unwrap(),
                    }],
                    ..SimpleSolveTask::default()
                },
            );

            let output = match result {
                Ok(pkgs) => pkgs
                    .records
                    .iter()
                    .format_with("\n", |pkg, f| {
                        let name = pkg.package_record.name.as_normalized();
                        let version = pkg.package_record.version.as_str();
                        let build = &pkg.package_record.build;
                        if build.is_empty() {
                            f(&format_args!("{name}={version}"))
                        } else {
                            f(&format_args!("{name}={version}={build}"))
                        }
                    })
                    .to_string(),
                Err(e) => e.to_string(),
            };

            insta::assert_snapshot!(output);
        }

        #[test]
        fn test_solve_conditional_dependencies() {
            crate::conditional_tests::solve_conditional_dependencies::<$T>();
        }

        #[test]
        fn test_solve_complex_conditional_dependencies() {
            crate::conditional_tests::solve_complex_conditional_dependencies::<$T>();
        }

        #[test]
        fn test_extras_basic() {
            crate::extras_tests::solve_extras_basic::<$T>();
        }

        #[test]
        fn test_extras_version_restriction() {
            crate::extras_tests::solve_extras_version_restriction::<$T>();
        }

        #[test]
        fn test_multiple_extras() {
            crate::extras_tests::solve_multiple_extras::<$T>();
        }

        #[test]
        fn test_extras_complex_constraints() {
            crate::extras_tests::solve_extras_complex_constraints::<$T>();
        }

        #[test]
        fn test_extras_select_version_providing_extra() {
            crate::extras_tests::solve_extras_select_version_providing_extra::<$T>();
        }

        #[test]
        fn test_extras_unsatisfiable_extra_is_not_dropped() {
            crate::extras_tests::solve_extras_unsatisfiable_extra_is_not_dropped::<$T>();
        }

        #[test]
        fn test_extras_unknown_extra_is_an_error() {
            crate::extras_tests::solve_extras_unknown_extra_is_an_error::<$T>();
        }

        #[test]
        fn test_solver_case_favored() {
            crate::solver_case_tests::solve_favored::<$T>();
        }

        #[test]
        fn test_solver_case_constraints() {
            crate::solver_case_tests::solve_constraints::<$T>();
        }

        #[test]
        fn test_missing_timestamps() {
            crate::timestamp_policy_tests::missing_timestamps::<$T>();
        }

        #[test]
        fn test_indexed_timestamp_cutoffs() {
            crate::timestamp_policy_tests::indexed_timestamp_cutoffs::<$T>();
        }

        #[test]
        fn test_exemption_cutoffs() {
            crate::timestamp_policy_tests::exemption_cutoffs::<$T>();
        }

        #[test]
        fn test_timestamp_overrides() {
            crate::timestamp_policy_tests::timestamp_overrides::<$T>();
        }

        #[test]
        fn test_timestamp_archive_fallback() {
            crate::timestamp_policy_tests::timestamp_archive_fallback::<$T>();
        }

        #[test]
        fn test_locked_package_newer_than_cutoff() {
            crate::timestamp_policy_tests::locked_package_newer_than_cutoff::<$T>();
        }

        #[test]
        fn test_solver_case_exclude_newer() {
            crate::solver_case_tests::solve_exclude_newer::<$T>();
        }

        #[test]
        fn test_solver_case_upgrade() {
            crate::solver_case_tests::solve_upgrade::<$T>();
        }

        #[test]
        fn test_solver_case_downgrade() {
            crate::solver_case_tests::solve_downgrade::<$T>();
        }

        #[test]
        fn test_solver_case_install_new() {
            crate::solver_case_tests::solve_install_new::<$T>();
        }

        #[test]
        fn test_solver_case_remove() {
            crate::solver_case_tests::solve_remove::<$T>();
        }

        #[test]
        fn test_solver_case_noop() {
            crate::solver_case_tests::solve_noop::<$T>();
        }

        #[test]
        fn test_conditional_root_requirement_satisfied() {
            crate::conditional_tests::solve_conditional_root_requirement_satisfied::<$T>();
        }

        #[test]
        fn test_conditional_root_requirement_not_satisfied() {
            crate::conditional_tests::solve_conditional_root_requirement_not_satisfied::<$T>();
        }

        #[test]
        fn test_conditional_root_requirement_with_logic() {
            crate::conditional_tests::solve_conditional_root_requirement_with_logic::<$T>();
        }

        #[test]
        fn test_rattler_issue_1917_platform_conditionals() {
            crate::conditional_tests::rattler_issue_1917_platform_conditionals::<$T>();
        }

        #[test]
        fn test_rattler_issue_1917_version_conditionals() {
            crate::conditional_tests::rattler_issue_1917_version_conditionals::<$T>();
        }

        #[test]
        fn test_solve_with_unparsable_dependency() {
            crate::solver_case_tests::solve_with_unparsable_dependency::<$T>();
        }

        #[test]
        fn test_multichannel_channel_priority() {
            crate::multichannel_tests::multichannel_channel_priority::<$T>();
        }

        #[test]
        fn test_multichannel_strict_priority_is_per_package() {
            crate::multichannel_tests::multichannel_strict_priority_is_per_package::<$T>();
        }

        #[test]
        fn test_multichannel_after_channel() {
            crate::multichannel_tests::multichannel_after_channel::<$T>();
        }

        #[test]
        fn test_multichannel_multiple_multichannels() {
            crate::multichannel_tests::multichannel_multiple_multichannels::<$T>();
        }

        #[test]
        fn test_multichannel_members_apart() {
            crate::multichannel_tests::multichannel_members_apart::<$T>();
        }

        #[test]
        fn test_multichannel_dependency_from_other_member() {
            crate::multichannel_tests::multichannel_dependency_from_other_member::<$T>();
        }

        #[test]
        fn test_multichannel_ties() {
            crate::multichannel_tests::multichannel_ties::<$T>();
        }
    };
}

#[cfg(feature = "libsolv_c")]
mod libsolv_c {
    #![allow(unused_imports)] // For some reason windows thinks this is an unused import.

    use std::collections::HashMap;

    use rattler_solve::{ChannelPriority, SolveStrategy};

    use super::{
        BuildString, FromStr, GenericVirtualPackage, ParseStrictness, SimpleSolveTask, SolveError,
        Version, dummy_channel_json_path, installed_package, solve, solve_real_world,
    };

    solver_backend_tests!(rattler_solve::libsolv_c::Solver);

    #[test]
    fn test_root_flags_are_unsupported() {
        crate::variant_flags_tests::solve_root_flags_are_unsupported::<
            rattler_solve::libsolv_c::Solver,
        >();
    }

    #[test]
    fn test_dependency_flags_are_unsupported() {
        crate::variant_flags_tests::solve_dependency_flags_are_unsupported::<
            rattler_solve::libsolv_c::Solver,
        >();
    }

    #[test]
    fn test_condition_flags_are_unsupported() {
        crate::variant_flags_tests::solve_condition_flags_are_unsupported::<
            rattler_solve::libsolv_c::Solver,
        >();
    }

    #[test]
    fn test_additional_packages() {
        crate::solver_case_tests::solve_additional_packages::<rattler_solve::libsolv_c::Solver>();
    }

    #[test]
    fn test_flag_preferences_are_unsupported() {
        crate::variant_flags_tests::solve_flag_preferences_are_unsupported::<
            rattler_solve::libsolv_c::Solver,
        >();
    }

    #[test]
    #[cfg(target_family = "unix")]
    fn test_solve_with_cached_solv_file_install_new() {
        use rattler_conda_types::{Channel, ChannelConfig, MatchSpec, RepoDataRecord};
        use rattler_solve::{SolverImpl, SolverTask};

        use super::read_repodata;

        let repo_data = read_repodata(&dummy_channel_json_path());

        let cached_repo_data = rattler_solve::libsolv_c::cache_repodata(
            Channel::from_str(
                "conda-forge",
                &ChannelConfig::default_with_root_dir(std::env::current_dir().unwrap()),
            )
            .unwrap()
            .platform_url(rattler_conda_types::Subdir::Linux64)
            .to_string(),
            &repo_data,
            None,
        )
        .unwrap();

        let libsolv_repodata = rattler_solve::libsolv_c::RepoData {
            records: repo_data.iter().collect(),
            solv_file: Some(&cached_repo_data),
            multi_channel: None,
        };

        let specs: Vec<MatchSpec> = vec!["foo<4".parse().unwrap()];

        let pkgs: Vec<RepoDataRecord> = rattler_solve::libsolv_c::Solver
            .solve(SolverTask {
                locked_packages: Vec::new(),
                virtual_packages: Vec::new(),
                available_packages: [libsolv_repodata],
                specs,
                constraints: Vec::new(),
                pinned_packages: Vec::new(),
                additional_packages: Vec::new(),
                timeout: None,
                channel_priority: ChannelPriority::default(),
                exclude_newer: None,
                strategy: SolveStrategy::default(),
                dependency_overrides: Vec::new(),
                excluded_candidates: HashMap::default(),
                flag_preferences: Vec::new(),
                cancellation_token: None,
            })
            .unwrap()
            .records;

        if pkgs.is_empty() {
            println!("No packages in the environment!");
        }

        assert_eq!(1, pkgs.len());
        let info = &pkgs[0];

        assert_eq!(
            "foo-3.0.2-py36h1af98f8_3.conda",
            info.identifier.to_string()
        );
        assert_eq!(
            "https://conda.anaconda.org/conda-forge/linux-64/foo-3.0.2-py36h1af98f8_3.conda",
            info.url.to_string()
        );
        assert_eq!(
            Some("https://conda.anaconda.org/conda-forge/"),
            info.channel.as_deref()
        );
        assert_eq!("foo", info.package_record.name.as_normalized());
        assert_eq!("linux-64", info.package_record.subdir);
        assert_eq!("3.0.2", info.package_record.version.to_string());
        assert_eq!("py36h1af98f8_3", info.package_record.build.as_str());
        assert_eq!(3, info.package_record.build_number);
        assert_eq!(
            rattler_digest::parse_digest_from_hex::<rattler_digest::Sha256>(
                "67a63bec3fd3205170eaad532d487595b8aaceb9814d13c6858d7bac3ef24cd4"
            )
            .as_ref()
            .unwrap(),
            info.package_record.sha256.as_ref().unwrap()
        );
        assert_eq!(
            rattler_digest::parse_digest_from_hex::<rattler_digest::Md5>(
                "fb731d9290f0bcbf3a054665f33ec94f"
            )
            .as_ref()
            .unwrap(),
            info.package_record.md5.as_ref().unwrap()
        );
    }
}

#[cfg(feature = "resolvo")]
mod resolvo {
    use std::{collections::HashMap, sync::Arc};

    use rattler_conda_types::{
        MatchSpec, PackageRecord, ParseMatchSpecOptions, ParseStrictness, RepoDataRecord,
        VersionWithSource,
        package::{BuildString, DistArchiveIdentifier},
    };
    use rattler_repodata_gateway::sparse::{PackageFormatSelection, SparseRepoData};
    use rattler_solve::{SolveStrategy, SolverImpl, SolverTask};
    use url::Url;

    use super::dummy_channel_with_optional_dependencies_json_path;
    use super::{
        FromStr, GenericVirtualPackage, PackageBuilder, SimpleSolveTask, SolveError, Version,
        dummy_channel_json_path, installed_package, solve, solve_real_world,
    };

    solver_backend_tests!(rattler_solve::resolvo::Solver);

    #[test]
    fn test_channel_qualified_depends() {
        crate::channel_qualified_depends_tests::channel_qualified_depends::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_conditional_root_requirement_binds_channel() {
        crate::conditional_tests::solve_conditional_root_requirement_binds_channel::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_multichannel_channel_specific_specs() {
        crate::multichannel_tests::multichannel_channel_specific_specs::<
            rattler_solve::resolvo::Solver,
        >();
    }

    /// Not part of `solver_backend_tests!` because libsolv does not support
    /// version-first channel priority.
    #[test]
    fn test_multichannel_version_first_ties() {
        crate::multichannel_tests::multichannel_version_first_ties::<rattler_solve::resolvo::Solver>(
        );
    }

    /// When a node in the conflict merges many versions, consecutive versions
    /// are shown as a range and a list with gaps is abbreviated with an
    /// ellipsis instead of printing every version.
    #[test]
    fn test_unsat_merged_versions_are_abbreviated() {
        // Twelve versions of `foo`: the odd ones depend on a `bar` that does not
        // exist and the even ones on a `baz` that does not exist. Each group
        // merges into one node, and each group has gaps where the other one is.
        let repo_data: Vec<RepoDataRecord> = (1..=12)
            .map(|major| {
                let version = format!("{major}.0");
                let dependency = if major % 2 == 1 {
                    "bar ==1.0"
                } else {
                    "baz ==1.0"
                };
                let mut record = PackageBuilder::new("foo")
                    .version(&version)
                    .depends([dependency])
                    .build();
                // Give each build a unique identifier so they are not deduplicated.
                record.identifier.identifier.version = version;
                record.identifier.identifier.build_string = format!("h{major}_0");
                record
            })
            .collect();

        let task = SolverTask {
            specs: vec![MatchSpec::from_str("foo", ParseStrictness::Lenient).unwrap()],
            ..SolverTask::from_iter([&repo_data])
        };

        let err = rattler_solve::resolvo::Solver.solve(task).unwrap_err();
        insta::assert_snapshot!(err, @r###"
        Cannot solve the request because of: foo * cannot be installed because there are no viable options:
        ├─ foo 2.0 | 4.0 | ... | 12.0 would require
        │  └─ baz ==1.0, for which no candidates were found.
        └─ foo 1.0 | 3.0 | ... | 11.0 would require
           └─ bar ==1.0, for which no candidates were found.
        "###);

        // Consecutive versions collapse into a range.
        let repo_data: Vec<RepoDataRecord> = (1..=8)
            .map(|major| {
                let version = format!("{major}.0");
                let mut record = PackageBuilder::new("foo")
                    .version(&version)
                    .depends(["bar ==1.0"])
                    .build();
                record.identifier.identifier.version = version;
                record.identifier.identifier.build_string = format!("h{major}_0");
                record
            })
            .collect();
        let task = SolverTask {
            specs: vec![MatchSpec::from_str("foo", ParseStrictness::Lenient).unwrap()],
            ..SolverTask::from_iter([&repo_data])
        };
        let err = rattler_solve::resolvo::Solver.solve(task).unwrap_err();
        insta::assert_snapshot!(err, @r###"
        Cannot solve the request because of: foo * cannot be installed because there are no viable options:
        └─ foo >=1.0,<=8.0 would require
           └─ bar ==1.0, for which no candidates were found.
        "###);
    }

    /// Two builds of the same version that clash would print identically, so
    /// their build strings are shown; lines that don't collide stay short.
    #[test]
    fn test_unsat_identical_versions_show_build_strings() {
        let record = |name: &str, version: &str, build: &str, depends: &[&str]| {
            let mut record = PackageBuilder::new(name)
                .version(version)
                .build_string(build)
                .depends(depends.iter().copied())
                .build();
            record.identifier.identifier.version = version.to_string();
            record.identifier.identifier.build_string = build.to_string();
            record
        };
        let repo_data = vec![
            record("mpi", "1.0", "mpich", &[]),
            record("mpi", "1.0", "openmpi", &[]),
            record("mpich", "4.3.0", "h1_0", &["mpi 1.0 mpich"]),
            record("openmpi", "5.0.8", "h2_0", &["mpi 1.0 openmpi"]),
        ];

        let task = SolverTask {
            specs: ["mpich", "openmpi"]
                .iter()
                .map(|s| MatchSpec::from_str(s, ParseStrictness::Lenient).unwrap())
                .collect(),
            ..SolverTask::from_iter([&repo_data])
        };

        let err = rattler_solve::resolvo::Solver.solve(task).unwrap_err();
        insta::assert_snapshot!(err, @"
        Cannot solve the request because of: The following packages are incompatible because they require conflicting versions of mpi
        ├─ mpich * can be installed with any of the following options:
        │  └─ mpich 4.3.0 would require
        │     └─ (A) mpi ==1.0 mpich, which can be installed with any of the following options:
        │        └─ mpi 1.0 mpich
        └─ openmpi * cannot be installed because there are no viable options:
           └─ openmpi 5.0.8 would require
              └─ mpi ==1.0 openmpi, which cannot be installed because there are no viable options:
                 └─ mpi 1.0 openmpi, which conflicts with mpi ==1.0 mpich (A)
        The conflict comes from these requested packages:
        └─ openmpi * conflicts with mpich *
        ");
    }

    #[test]
    fn test_flags_select_matching_variant() {
        crate::variant_flags_tests::solve_flags_select_matching_variant::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_dependency_flags_select_matching_variant() {
        crate::variant_flags_tests::solve_dependency_flags_select_matching_variant::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_flag_preferences_order_variants() {
        crate::variant_flags_tests::solve_flag_preferences_order_variants::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_invalid_flag_preferences_are_rejected() {
        crate::variant_flags_tests::solve_invalid_flag_preferences_are_rejected::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_solve_locked() {
        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors >=2"],
                pinned_packages: vec![installed_package(
                    "conda-forge",
                    "linux-64",
                    "bors",
                    "1.0",
                    "bla_1",
                    1,
                )],
                ..SimpleSolveTask::default()
            },
        );

        // We expect an error here. `bors` is pinned to 1, but we try to install `>=2`.
        insta::assert_snapshot!(result.unwrap_err());
    }

    /// Excluding the candidate the solver would otherwise pick makes it fall
    /// back to the next one instead of failing.
    ///
    /// The dummy channel carries the preferred version as both `.conda` and
    /// `.tar.bz2`. Excluding the `.conda` must surface the same-version
    /// `.tar.bz2` rather than downgrade: archive dedup may not throw away a
    /// record whose preferred twin the caller ruled out.
    #[test]
    fn test_excluded_candidate_falls_back_to_next() {
        let preferred = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors"],
                ..SimpleSolveTask::default()
            },
        )
        .unwrap()
        .records
        .into_iter()
        .find(|record| record.package_record.name.as_normalized() == "bors")
        .expect("the solve should contain bors");

        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors"],
                excluded_candidates: HashMap::from([(
                    preferred.url.clone(),
                    "not available locally".into(),
                )]),
                ..SimpleSolveTask::default()
            },
        )
        .unwrap();

        let chosen = result
            .records
            .iter()
            .find(|record| record.package_record.name.as_normalized() == "bors")
            .expect("the solve should still contain bors");

        assert_ne!(chosen.url, preferred.url);
        assert_eq!(
            chosen.package_record.version, preferred.package_record.version,
            "the same-version .tar.bz2 should be picked instead of a downgrade"
        );
        assert!(
            chosen.url.as_str().ends_with(".tar.bz2"),
            "expected the .tar.bz2 twin, got {}",
            chosen.url
        );
    }

    /// When an exclusion is what makes a solve impossible, the reason the
    /// caller gave is part of the error.
    #[test]
    fn test_excluded_candidate_reason_is_reported() {
        let preferred = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors"],
                ..SimpleSolveTask::default()
            },
        )
        .unwrap()
        .records
        .into_iter()
        .find(|record| record.package_record.name.as_normalized() == "bors")
        .expect("the solve should contain bors");

        // Ask for exactly the version that was just excluded, so no other
        // candidate can satisfy the request. The version exists as both
        // `.conda` and `.tar.bz2`, and both have to be ruled out or the
        // other format satisfies the spec.
        let spec = format!("bors =={}", preferred.package_record.version);
        let reason: Arc<str> = "not available locally".into();
        let tarball_url =
            Url::parse(&preferred.url.as_str().replace(".conda", ".tar.bz2")).unwrap();
        let err = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &[&spec],
                excluded_candidates: HashMap::from([
                    (preferred.url.clone(), Arc::clone(&reason)),
                    (tarball_url, reason),
                ]),
                ..SimpleSolveTask::default()
            },
        )
        .expect_err("every candidate of the requested version was excluded");

        assert!(
            err.to_string().contains("not available locally"),
            "the exclusion reason should be reported, got: {err}"
        );
    }

    /// An excluded record must stay excluded even when the caller also passes
    /// it as a locked (favored) package.
    ///
    /// Favored records are interned as their own solvables, so an exclusion
    /// applied only to the repodata pass would miss them - and favoring means
    /// the solver *prefers* them, so the excluded record would win.
    #[test]
    fn test_excluded_candidate_is_not_resurrected_by_favoring() {
        let preferred = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors"],
                ..SimpleSolveTask::default()
            },
        )
        .unwrap()
        .records
        .into_iter()
        .find(|record| record.package_record.name.as_normalized() == "bors")
        .expect("the solve should contain bors");

        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors"],
                // The same record the caller favors is also excluded.
                installed_packages: vec![preferred.clone()],
                excluded_candidates: HashMap::from([(
                    preferred.url.clone(),
                    "not available locally".into(),
                )]),
                ..SimpleSolveTask::default()
            },
        )
        .unwrap();

        let chosen = result
            .records
            .iter()
            .find(|record| record.package_record.name.as_normalized() == "bors")
            .expect("the solve should still contain bors");

        assert_ne!(
            chosen.url, preferred.url,
            "an excluded record must not be selected just because it was favored"
        );
    }

    /// A pinned record that is also excluded makes the solve unsatisfiable
    /// when the package is needed.
    ///
    /// The pin says "only this one", the exclusion says "not this one".
    /// Dropping either constraint silently would let the solver pick a
    /// different version of a package the caller pinned on purpose.
    #[test]
    fn test_excluded_candidate_keeps_its_pin() {
        let pinned = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors"],
                ..SimpleSolveTask::default()
            },
        )
        .unwrap()
        .records
        .into_iter()
        .find(|record| record.package_record.name.as_normalized() == "bors")
        .expect("the solve should contain bors");

        let err = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors"],
                pinned_packages: vec![pinned.clone()],
                excluded_candidates: HashMap::from([(
                    pinned.url.clone(),
                    "not available locally".into(),
                )]),
                ..SimpleSolveTask::default()
            },
        )
        .expect_err("the pinned candidate is excluded, no other may be picked");

        assert!(
            err.to_string().contains("not available locally"),
            "the exclusion reason should be reported, got: {err}"
        );
    }

    /// A pinned record that is excluded but not needed by any spec does not
    /// poison the solve.
    #[test]
    fn test_excluded_pin_of_an_unrequested_package_is_harmless() {
        let pinned = installed_package("conda-forge", "linux-64", "bors", "1.0", "bla_1", 1);

        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["foo"],
                pinned_packages: vec![pinned.clone()],
                excluded_candidates: HashMap::from([(
                    pinned.url.clone(),
                    "not available locally".into(),
                )]),
                ..SimpleSolveTask::default()
            },
        )
        .unwrap();

        assert!(
            result
                .records
                .iter()
                .all(|record| record.package_record.name.as_normalized() != "bors"),
            "the excluded pinned package should simply not be part of the solution"
        );
    }

    /// The `libsolv_c` backend cannot honour exclusions, so it must refuse the
    /// task rather than quietly solve without them.
    #[cfg(feature = "libsolv_c")]
    #[test]
    fn test_excluded_candidates_unsupported_by_libsolv_c() {
        let err = solve::<rattler_solve::libsolv_c::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["bors"],
                excluded_candidates: HashMap::from([(
                    Url::parse("https://example.com/noarch/bors-2.1-bla_1.tar.bz2").unwrap(),
                    "not available locally".into(),
                )]),
                ..SimpleSolveTask::default()
            },
        )
        .expect_err("libsolv_c should reject excluded candidates");

        assert!(matches!(err, SolveError::UnsupportedOperations(_)), "{err}");
    }

    #[test]
    fn test_issue_717() {
        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["issue_717"],
                ..SimpleSolveTask::default()
            },
        );

        // We expect an error here. `bors` is pinned to 1, but we try to install `>=2`.
        insta::assert_snapshot!(result.unwrap_err());
    }

    #[test]
    fn test_exclude_newer_error() {
        let date = "2021-12-12T12:12:12Z".parse::<Timestamp>().unwrap();

        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["foo>=4"],
                exclude_newer: Some(date.into()),
                ..SimpleSolveTask::default()
            },
        );

        // We expect an error here. `bors` is pinnend to 1, but we try to install `>=2`.
        insta::assert_snapshot!(result.unwrap_err());
    }

    #[test]
    fn test_unsolvable_conflict_summary() {
        use rattler_solve::{ExclusionReason, TimestampExclusionReason};

        let conflict = |task: SimpleSolveTask<'_>| {
            let result =
                solve::<rattler_solve::resolvo::Solver>(&[dummy_channel_json_path()], task);
            let Err(SolveError::Unsolvable(unsolvable)) = result else {
                panic!("expected an unsolvable error, got {result:?}");
            };
            *unsolvable
                .conflict
                .expect("resolvo summarizes the conflict")
        };

        // The cutoff rules out foo >=4. The bors constraint is unrelated.
        let cutoff = "2021-12-12T12:12:12Z".parse::<Timestamp>().unwrap();
        let summary = conflict(SimpleSolveTask {
            specs: &["foo"],
            constraints: vec!["foo>=4", "bors<100"],
            exclude_newer: Some(cutoff.into()),
            ..SimpleSolveTask::default()
        });
        assert_eq!(
            summary
                .constraints
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["foo >=4"]
        );
        // The conflict can also include excluded builds of foo 3.0.2.
        let excluded = summary
            .excluded
            .iter()
            .map(|package| {
                (
                    format!(
                        "{} {} {}",
                        package.name.as_normalized(),
                        package.version,
                        package.build
                    ),
                    package.reason.clone(),
                )
            })
            .collect::<Vec<_>>();
        let newer_than_cutoff =
            ExclusionReason::ExcludeNewer(TimestampExclusionReason::NewerThanCutoff { cutoff });
        assert!(
            excluded
                .iter()
                .any(|(package, _)| package.starts_with("foo 4.0.2 ")),
            "{excluded:?}"
        );
        assert!(
            excluded.iter().all(
                |(package, reason)| package.starts_with("foo ") && *reason == newer_than_cutoff
            ),
            "{excluded:?}"
        );
        let unique: std::collections::HashSet<_> =
            excluded.iter().map(|(package, _)| package).collect();
        assert_eq!(unique.len(), excluded.len(), "{excluded:?}");

        // xbar requires xfoo >=2, which conflicts with the root constraint.
        let summary = conflict(SimpleSolveTask {
            specs: &["xbar"],
            constraints: vec!["xfoo==1"],
            ..SimpleSolveTask::default()
        });
        assert_eq!(
            summary
                .constraints
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["xfoo ==1"]
        );
        assert_eq!(summary.excluded, []);
    }

    /// Try to solve a package with a direct url, and then try to do it again
    /// without having it in the repodata.
    #[test]
    fn test_solve_on_url() {
        let url_str =
            "https://conda.anaconda.org/conda-forge/linux-64/_libgcc_mutex-0.1-conda_forge.tar.bz2";
        let url = Url::parse(url_str).unwrap();

        // Create a match spec for a package that is not in the repodata
        let specs: Vec<_> = vec![MatchSpec::from_str(url_str, ParseStrictness::Lenient).unwrap()];

        // Create RepoData with only the package from the url, so the solver can find it
        let package_record = PackageRecord::new(
            // // Only defining the name, version and url is enough for the solver to find the
            // package direct_url: Some(url.clone()),
            "_libgcc_mutex".parse().unwrap(),
            VersionWithSource::from_str("0.1", ParseStrictness::Strict).unwrap(),
            "0".parse::<BuildString>().unwrap(),
        );
        let repo_data: Vec<RepoDataRecord> = vec![RepoDataRecord {
            package_record: package_record.clone(),
            // Mocking the rest of the fields
            identifier: DistArchiveIdentifier::try_from_url(&url).unwrap(),
            url: url.clone(),
            channel: None,
        }];

        // Completely clean solver task, except for the specs and RepoData
        let task = SolverTask {
            locked_packages: vec![],
            virtual_packages: vec![],
            specs: specs.clone(),
            constraints: vec![],
            pinned_packages: vec![],
            exclude_newer: None,
            strategy: SolveStrategy::default(),
            ..SolverTask::from_iter([&repo_data])
        };

        let pkgs: Vec<RepoDataRecord> = rattler_solve::resolvo::Solver.solve(task).unwrap().records;

        assert_eq!(pkgs.len(), 1);
        assert_eq!(pkgs[0].package_record.name.as_normalized(), "_libgcc_mutex");
        assert_eq!(pkgs[0].url, url.clone());
        assert_eq!(
            pkgs[0].package_record.version,
            Version::from_str("0.1", ParseStrictness::Strict).unwrap(),
            "expected lowest version of _libgcc_mutex"
        );

        // -----------------------------------------------------------------------------------------
        // Break the url in the repodata, making it not a direct url record.

        let repo_data: Vec<RepoDataRecord> = vec![RepoDataRecord {
            package_record,
            identifier: DistArchiveIdentifier::try_from_url(&url).unwrap(),
            url: Url::from_str("https://false.dont").unwrap(),
            channel: None,
        }];

        // Completely clean solver task, except for the specs and RepoData
        let task = SolverTask {
            locked_packages: vec![],
            virtual_packages: vec![],
            specs,
            constraints: vec![],
            pinned_packages: vec![],
            exclude_newer: None,
            strategy: SolveStrategy::default(),
            ..SolverTask::from_iter([&repo_data])
        };

        let solve_error = rattler_solve::resolvo::Solver.solve(task).unwrap_err();

        assert!(matches!(solve_error, SolveError::Unsolvable(_)));
    }

    /// Verifies that a [`CancellationToken`] that is already cancelled causes
    /// the solver to return [`SolveError::Cancelled`] immediately.
    #[test]
    fn test_cancellation_token_pre_cancelled() {
        use rattler_solve::CancellationToken;

        let cancellation_token = CancellationToken::new();
        cancellation_token.cancel();

        let specs: Vec<MatchSpec> = vec!["foo".parse().unwrap()];

        let task = SolverTask {
            specs,
            cancellation_token: Some(cancellation_token),
            ..SolverTask::from_iter([&[] as &[RepoDataRecord]])
        };

        let solve_error = rattler_solve::resolvo::Solver.solve(task).unwrap_err();
        assert!(matches!(solve_error, SolveError::Cancelled));
    }

    #[test]
    fn test_panic_on_constraint() {
        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_json_path()],
            SimpleSolveTask {
                specs: &["xbar"],
                constraints: vec!["xfoo==1"],
                pinned_packages: vec![installed_package(
                    "conda-forge",
                    "linux-64",
                    "xfoo",
                    "1",
                    "xxx",
                    1,
                )],
                ..SimpleSolveTask::default()
            },
        );

        insta::assert_snapshot!(result.unwrap_err());
    }

    /// A test that checks that if two extras have conflicting dependencies the
    /// solution is unsolvable.
    #[test]
    fn test_optional_dependency_conflicting_extras() {
        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_with_optional_dependencies_json_path()],
            SimpleSolveTask {
                specs: &["conflicting-extras[extras=[extra1, extra2]]"],
                ..SimpleSolveTask::default()
            },
        );

        insta::assert_snapshot!(result.unwrap_err(), @"
        Cannot solve the request because of: The following packages are incompatible because they require conflicting versions of bar
        ├─ conflicting-extras[extra1] can be installed with any of the following options:
        │  └─ conflicting-extras[extra1]
        ├─ conflicting-extras[extra2] can be installed with any of the following options:
        │  └─ conflicting-extras[extra2]
        └─ conflicting-extras [extras=[extra1, extra2]] cannot be installed because there are no viable options:
           └─ conflicting-extras 1 would require
              ├─ (A) bar >=2; if conflicting-extras[extra2], which can be installed with any of the following options:
              │  └─ bar 2
              └─ bar <2; if conflicting-extras[extra1], which cannot be installed because there are no viable options:
                 └─ bar 1, which conflicts with bar >=2 (A)
        The conflict comes from these requested packages:
        └─ conflicting-extras [extras=[extra1, extra2]] conflicts with conflicting-extras[extra1] and conflicting-extras[extra2]
        ");
    }

    /// A test that checks that extras can cause conflicts with other package
    /// dependencies.
    #[test]
    fn test_optional_dependency_conflicting_with_package() {
        let result = solve::<rattler_solve::resolvo::Solver>(
            &[dummy_channel_with_optional_dependencies_json_path()],
            SimpleSolveTask {
                specs: &["conflicting-extras[extras=[extra1]]", "bar>=2"],
                ..SimpleSolveTask::default()
            },
        );

        insta::assert_snapshot!(result.unwrap_err(), @"
        Cannot solve the request because of: The following packages are incompatible because they require conflicting versions of bar
        ├─ conflicting-extras[extra1] can be installed with any of the following options:
        │  └─ conflicting-extras[extra1]
        ├─ (A) bar >=2 can be installed with any of the following options:
        │  └─ bar 2
        └─ conflicting-extras [extras=[extra1]] cannot be installed because there are no viable options:
           └─ conflicting-extras 1 would require
              └─ bar <2; if conflicting-extras[extra1], which cannot be installed because there are no viable options:
                 └─ bar 1, which conflicts with bar >=2 (A)
        The conflict comes from these requested packages:
        └─ conflicting-extras [extras=[extra1]] conflicts with conflicting-extras[extra1] and bar >=2
        ");
    }

    #[test]
    fn test_sparse_repodata_loads_extra_dependencies() {
        let repo_data =
            super::read_sparse_repodata(&dummy_channel_with_optional_dependencies_json_path());

        for (spec, expected) in [
            ("bar <2", "bar 1"),
            ("foo[extras=[with-bar]]", "bar 1, foo 1"),
        ] {
            let spec =
                MatchSpec::from_str(spec, ParseMatchSpecOptions::lenient().with_extras(true))
                    .unwrap();
            let package_names = spec.name.as_exact().cloned().into_iter();
            let records = SparseRepoData::load_records_recursive(
                [&repo_data],
                package_names,
                None,
                PackageFormatSelection::default(),
            )
            .unwrap();
            let result = rattler_solve::resolvo::Solver
                .solve(SolverTask {
                    specs: vec![spec],
                    ..SolverTask::from_iter(&records)
                })
                .unwrap();
            let mut packages = result
                .records
                .iter()
                .map(|record| {
                    format!(
                        "{} {}",
                        record.package_record.name.as_normalized(),
                        record.package_record.version
                    )
                })
                .collect::<Vec<_>>();
            packages.sort();
            assert_eq!(packages.join(", "), expected);
        }
    }

    // Candidate ordering tests (resolvo-specific)

    #[test]
    fn test_prefers_build_with_highest_dependency() {
        crate::sorting_tests::solve_prefers_build_with_highest_dependency::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_prefers_build_with_highest_dependency_with_bare_requirement() {
        crate::sorting_tests::solve_prefers_build_with_highest_dependency_with_bare_requirement::<
            rattler_solve::resolvo::Solver,
        >();
    }

    // Strategy tests (resolvo-specific)

    #[test]
    fn test_lowest_version_strategy() {
        crate::strategy_tests::solve_lowest_version_strategy::<rattler_solve::resolvo::Solver>();
    }

    #[test]
    fn test_lowest_version_strategy_transitive() {
        crate::strategy_tests::solve_lowest_version_strategy_transitive::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_lowest_version_direct_strategy() {
        crate::strategy_tests::solve_lowest_version_direct_strategy::<rattler_solve::resolvo::Solver>(
        );
    }

    #[test]
    fn test_dependency_override_basic() {
        crate::solver_case_tests::solve_dependency_override_basic::<rattler_solve::resolvo::Solver>(
        );
    }

    #[test]
    fn test_dependency_override_no_match() {
        crate::solver_case_tests::solve_dependency_override_no_match::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_dependency_override_multiple() {
        crate::solver_case_tests::solve_dependency_override_multiple::<
            rattler_solve::resolvo::Solver,
        >();
    }

    #[test]
    fn test_additional_packages() {
        crate::solver_case_tests::solve_additional_packages::<rattler_solve::resolvo::Solver>();
    }

    /// Not part of `solver_backend_tests!` because libsolv does not support
    /// version-first channel priority.
    #[test]
    fn test_additional_packages_version_first() {
        crate::solver_case_tests::solve_additional_packages_version_first::<
            rattler_solve::resolvo::Solver,
        >();
    }
}

#[derive(Default)]
struct SimpleSolveTask<'a> {
    specs: &'a [&'a str],
    constraints: Vec<&'a str>,
    installed_packages: Vec<RepoDataRecord>,
    pinned_packages: Vec<RepoDataRecord>,
    virtual_packages: Vec<GenericVirtualPackage>,
    exclude_newer: Option<ExcludeNewer>,
    strategy: SolveStrategy,
    excluded_candidates: HashMap<Url, Arc<str>>,
}

fn solve<T: SolverImpl + Default>(
    repo_path: &[String],
    task: SimpleSolveTask<'_>,
) -> Result<SolverResult, SolveError> {
    let repo_data = repo_path
        .iter()
        .map(|path| read_repodata(path))
        .collect::<Vec<_>>();

    let specs: Vec<_> = task
        .specs
        .iter()
        .map(|m| {
            MatchSpec::from_str(m, ParseMatchSpecOptions::lenient().with_extras(true)).unwrap()
        })
        .collect();

    let constraints = task
        .constraints
        .into_iter()
        .map(|m| {
            MatchSpec::from_str(m, ParseMatchSpecOptions::lenient().with_extras(true)).unwrap()
        })
        .collect();

    let task = SolverTask {
        locked_packages: task.installed_packages.iter().collect(),
        virtual_packages: task.virtual_packages,
        specs,
        constraints,
        pinned_packages: task.pinned_packages.iter().collect(),
        exclude_newer: task.exclude_newer.clone(),
        strategy: task.strategy,
        excluded_candidates: task.excluded_candidates,
        ..SolverTask::from_iter(&repo_data)
    };

    let pkgs = T::default().solve(task)?;

    if pkgs.records.is_empty() {
        println!("No packages in the environment!");
    }

    Ok(pkgs)
}

#[derive(Default)]
struct CompareTask<'a> {
    specs: Vec<&'a str>,
    exclude_newer: Option<ExcludeNewer>,
}

fn compare_solve(task: CompareTask<'_>) {
    let specs = task
        .specs
        .iter()
        .map(|s| MatchSpec::from_str(s, ParseStrictness::Lenient).unwrap())
        .collect::<Vec<_>>();

    let sparse_repo_data = read_real_world_repo_data();

    let names = specs.iter().filter_map(|s| s.name.clone().into_exact());
    let available_packages = SparseRepoData::load_records_recursive(
        sparse_repo_data,
        names,
        None,
        PackageFormatSelection::default(),
    )
    .unwrap();

    let extract_pkgs = |records: Vec<RepoDataRecord>| {
        let mut pkgs = records
            .into_iter()
            .map(|pkg| {
                let name = pkg.package_record.name.as_normalized();
                let version = &pkg.package_record.version;
                let build = &pkg.package_record.build;
                if build.is_empty() {
                    format!("{name} {version}")
                } else {
                    format!("{name} {version} {build}")
                }
            })
            .collect::<Vec<_>>();

        // The order of packages is nondeterministic, so we sort them to ensure we can
        // compare them to a previous run
        pkgs.sort();
        pkgs
    };

    let mut results = Vec::new();

    #[cfg(feature = "libsolv_c")]
    {
        let start_solve = Instant::now();
        results.push((
            "libsolv_c",
            extract_pkgs(
                rattler_solve::libsolv_c::Solver
                    .solve(SolverTask {
                        specs: specs.clone(),
                        exclude_newer: task.exclude_newer.clone(),
                        ..SolverTask::from_iter(&available_packages)
                    })
                    .unwrap()
                    .records,
            ),
        ));
        let end_solve = Instant::now();
        println!("libsolv_c took {}ms", (end_solve - start_solve).as_millis());
    }

    #[cfg(feature = "resolvo")]
    {
        let start_solve = Instant::now();
        results.push((
            "resolvo",
            extract_pkgs(
                rattler_solve::resolvo::Solver
                    .solve(SolverTask {
                        specs: specs.clone(),
                        exclude_newer: task.exclude_newer.clone(),
                        ..SolverTask::from_iter(&available_packages)
                    })
                    .unwrap()
                    .records,
            ),
        ));
        let end_solve = Instant::now();
        println!("resolvo took {}ms", (end_solve - start_solve).as_millis());
    }

    results.into_iter().fold(None, |previous, current| {
        let previous = match previous {
            Some(previous) => previous,
            None => return Some(current),
        };

        similar_asserts::assert_eq!(
            &previous.1,
            &current.1,
            "The result between {} and {} differs",
            &previous.0,
            &current.0
        );

        Some(current)
    });
}

#[test]
fn compare_solve_tensorboard() {
    compare_solve(CompareTask {
        specs: vec!["tensorboard=2.1.1", "grpc-cpp=1.39.1"],
        ..CompareTask::default()
    });
}

#[test]
fn compare_solve_python() {
    compare_solve(CompareTask {
        specs: vec!["python=3.9"],
        ..CompareTask::default()
    });
}

#[test]
fn compare_solve_tensorflow() {
    compare_solve(CompareTask {
        specs: vec!["tensorflow"],
        ..CompareTask::default()
    });
}

#[test]
fn compare_solve_quetz() {
    compare_solve(CompareTask {
        specs: vec!["quetz"],
        ..CompareTask::default()
    });
}

#[test]
fn compare_solve_xtensor_xsimd() {
    compare_solve(CompareTask {
        specs: vec!["xtensor", "xsimd"],
        ..CompareTask::default()
    });
}

fn solve_to_get_channel_of_spec<T: SolverImpl + Default>(
    spec_str: &str,
    expected_channel: &str,
    repo_data: Vec<&SparseRepoData>,
    channel_priority: ChannelPriority,
) {
    let spec = MatchSpec::from_str(spec_str, ParseStrictness::Lenient).unwrap();
    let specs = vec![spec.clone()];
    let names = specs.iter().filter_map(|s| s.name.clone().into_exact());

    let available_packages = SparseRepoData::load_records_recursive(
        repo_data,
        names,
        None,
        PackageFormatSelection::default(),
    )
    .unwrap();

    let task = SolverTask {
        specs: specs.clone(),
        channel_priority,
        ..SolverTask::from_iter(&available_packages)
    };

    let result: Vec<RepoDataRecord> = T::default().solve(task).unwrap().records;

    let record = result
        .iter()
        .find(|record| spec.name.matches(&record.package_record.name));
    assert_eq!(record.unwrap().channel, Some(expected_channel.to_string()));
}

#[test]
fn channel_specific_requirement() {
    let repodata = vec![
        read_conda_forge_sparse_repo_data(),
        read_pytorch_sparse_repo_data(),
    ];
    solve_to_get_channel_of_spec::<rattler_solve::resolvo::Solver>(
        "conda-forge::pytorch-cpu",
        "https://conda.anaconda.org/conda-forge/",
        repodata.clone(),
        ChannelPriority::Strict,
    );
    solve_to_get_channel_of_spec::<rattler_solve::resolvo::Solver>(
        "conda-forge::pytorch-cpu",
        "https://conda.anaconda.org/conda-forge/",
        repodata.clone(),
        ChannelPriority::Disabled,
    );
    solve_to_get_channel_of_spec::<rattler_solve::resolvo::Solver>(
        "pytorch::pytorch-cpu",
        "https://conda.anaconda.org/pytorch/",
        repodata.clone(),
        ChannelPriority::Strict,
    );
    solve_to_get_channel_of_spec::<rattler_solve::resolvo::Solver>(
        "pytorch::pytorch-cpu",
        "https://conda.anaconda.org/pytorch/",
        repodata,
        ChannelPriority::Disabled,
    );
}

#[test]
fn channel_priority_strict() {
    // Solve with conda-forge as the first channel
    let repodata = vec![
        read_conda_forge_sparse_repo_data(),
        read_pytorch_sparse_repo_data(),
    ];
    solve_to_get_channel_of_spec::<rattler_solve::resolvo::Solver>(
        "pytorch-cpu",
        "https://conda.anaconda.org/conda-forge/",
        repodata,
        ChannelPriority::Strict,
    );

    // Solve with pytorch as the first channel
    let repodata = vec![
        read_pytorch_sparse_repo_data(),
        read_conda_forge_sparse_repo_data(),
    ];
    solve_to_get_channel_of_spec::<rattler_solve::resolvo::Solver>(
        "pytorch-cpu",
        "https://conda.anaconda.org/pytorch/",
        repodata,
        ChannelPriority::Strict,
    );
}

#[test]
#[should_panic(
    expected = "called `Result::unwrap()` on an `Err` value: Unsolvable(UnsolvableError { messages: [\"The following packages \
    are incompatible\\n└─ pytorch-cpu ==0.4.1 py36_cpu_1 cannot be installed because there are no \
    viable options:\\n   └─ pytorch-cpu 0.4.1 is excluded because due to strict channel priority \
    not using this option from: 'https://conda.anaconda.org/pytorch/'\\n\"]"
)]
fn channel_priority_strict_panic() {
    let repodata = vec![
        read_conda_forge_sparse_repo_data(),
        read_pytorch_sparse_repo_data(),
    ];
    solve_to_get_channel_of_spec::<rattler_solve::resolvo::Solver>(
        "pytorch-cpu=0.4.1=py36_cpu_1",
        "https://conda.anaconda.org/pytorch/",
        repodata,
        ChannelPriority::Strict,
    );
}

#[test]
fn channel_priority_disabled() {
    let repodata = vec![
        read_conda_forge_sparse_repo_data(),
        read_pytorch_sparse_repo_data(),
    ];
    solve_to_get_channel_of_spec::<rattler_solve::resolvo::Solver>(
        "pytorch-cpu=0.4.1=py36_cpu_1",
        "https://conda.anaconda.org/pytorch/",
        repodata,
        ChannelPriority::Disabled,
    );
}

fn version_tie_channels() -> (Vec<RepoDataRecord>, Vec<RepoDataRecord>) {
    // Both channels carry foo 1.0, the lower-priority channel with a higher
    // build number.
    let channel_a = vec![
        PackageBuilder::new("foo")
            .version("1.0")
            .build_string("0")
            .build_number(0)
            .channel("channel-a")
            .build(),
    ];
    let channel_b = vec![
        PackageBuilder::new("foo")
            .version("1.0")
            .build_string("3")
            .build_number(3)
            .channel("channel-b")
            .build(),
    ];
    (channel_a, channel_b)
}

/// - Disabled channel priority doesn't consult the channel, so the version tie
/// goes to the higher build number from the lower-priority channel.
/// - Version-first channel priority breaks the tie by the channel order before
/// the build number, matching conda's sort order for disabled channel
/// priority. A higher version wins under both modes regardless of the channel
/// order.
#[rstest]
#[case::disabled(ChannelPriority::Disabled, "channel-b")]
#[case::version_first(ChannelPriority::VersionFirst, "channel-a")]
fn channel_priority_version_tie(
    #[case] channel_priority: ChannelPriority,
    #[case] tie_winner: &str,
) {
    let (channel_a, channel_b) = version_tie_channels();

    let task = SolverTask {
        specs: vec![MatchSpec::from_str("foo", ParseStrictness::Lenient).unwrap()],
        channel_priority,
        ..SolverTask::from_iter([&channel_a, &channel_b])
    };
    let records = rattler_solve::resolvo::Solver.solve(task).unwrap().records;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].channel.as_deref(), Some(tie_winner));

    let channel_b_newer = vec![
        PackageBuilder::new("foo")
            .version("2.0")
            .channel("channel-b")
            .build(),
    ];
    let task = SolverTask {
        specs: vec![MatchSpec::from_str("foo", ParseStrictness::Lenient).unwrap()],
        channel_priority,
        ..SolverTask::from_iter([&channel_a, &channel_b_newer])
    };
    let records = rattler_solve::resolvo::Solver.solve(task).unwrap().records;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].channel.as_deref(), Some("channel-b"));
}

#[cfg(feature = "libsolv_c")]
#[test]
fn channel_priority_version_first_unsupported_by_libsolv() {
    let (channel_a, channel_b) = version_tie_channels();

    let task = SolverTask {
        specs: vec![MatchSpec::from_str("foo", ParseStrictness::Lenient).unwrap()],
        channel_priority: ChannelPriority::VersionFirst,
        ..SolverTask::from_iter([&channel_a, &channel_b])
    };
    let result = rattler_solve::libsolv_c::Solver.solve(task);
    assert!(matches!(
        result,
        Err(rattler_solve::SolveError::UnsupportedOperations(_))
    ));
}

fn execute_dependency_driven_fall_back_test<AbstractSolver: SolverImpl + Default>() {
    let channel_a = vec![
        PackageBuilder::new("pandas")
            .version("1.0")
            .channel("channel-a")
            .depends(["numpy"])
            .build(),
    ];
    let channel_b = vec![
        PackageBuilder::new("pandas")
            .version("2.0")
            .channel("channel-b")
            .depends(["numpy"])
            .build(),
        PackageBuilder::new("numpy")
            .version("1.0")
            .channel("channel-b")
            .build(),
    ];
    let channel_c = vec![
        PackageBuilder::new("numpy")
            .version("3.0")
            .channel("channel-c")
            .build(),
    ];

    // Solving the dependencies with Flexible channel priority: we verify that
    // numpy is taken from the second channel as it has higher priority
    let task = SolverTask {
        specs: vec![MatchSpec::from_str("pandas", ParseStrictness::Lenient).unwrap()],
        channel_priority: ChannelPriority::Flexible,
        ..SolverTask::from_iter([&channel_a, &channel_b, &channel_c])
    };

    let records = AbstractSolver::default()
        .solve(task)
        .expect("flexible priority should solve the given environment")
        .records;

    let pandas = records
        .iter()
        .find(|r| r.package_record.name.as_normalized() == "pandas")
        .expect("pandas should be in the solution");
    let numpy = records
        .iter()
        .find(|r| r.package_record.name.as_normalized() == "numpy")
        .expect("numpy should be in the solution");

    assert_eq!(pandas.channel.as_deref(), Some("channel-a"));
    assert_eq!(pandas.package_record.version.to_string(), "1.0");
    assert_eq!(numpy.channel.as_deref(), Some("channel-b"));
    assert_eq!(numpy.package_record.version.to_string(), "1.0");

    // Solving the dependencies with Disabled channel priority: we verify that
    // both packages are solved with the highest versions
    let task = SolverTask {
        specs: vec![MatchSpec::from_str("pandas", ParseStrictness::Lenient).unwrap()],
        channel_priority: ChannelPriority::Disabled,
        ..SolverTask::from_iter([&channel_a, &channel_b, &channel_c])
    };

    let records = AbstractSolver::default()
        .solve(task)
        .expect("disabled priority should solve the given environment")
        .records;

    let pandas = records
        .iter()
        .find(|r| r.package_record.name.as_normalized() == "pandas")
        .expect("pandas should be in the solution");
    let numpy = records
        .iter()
        .find(|r| r.package_record.name.as_normalized() == "numpy")
        .expect("numpy should be in the solution");

    assert_eq!(pandas.channel.as_deref(), Some("channel-b"));
    assert_eq!(pandas.package_record.version.to_string(), "2.0");
    assert_eq!(numpy.channel.as_deref(), Some("channel-c"));
    assert_eq!(numpy.package_record.version.to_string(), "3.0");
}

#[cfg(feature = "libsolv_c")]
#[test]
#[should_panic(
    expected = "called `Result::unwrap()` on an `Err` value: Unsolvable(UnsolvableError { messages: [\"package \
    pytorch-cpu-0.4.1-py36_cpu_1 is excluded by strict repo priority\"]"
)]
fn channel_priority_strict_libsolv_c() {
    let repodata = vec![
        read_conda_forge_sparse_repo_data(),
        read_pytorch_sparse_repo_data(),
    ];

    solve_to_get_channel_of_spec::<rattler_solve::libsolv_c::Solver>(
        "pytorch-cpu=0.4.1=py36_cpu_1",
        "https://conda.anaconda.org/pytorch/",
        repodata,
        ChannelPriority::Strict,
    );
}

#[cfg(feature = "libsolv_c")]
#[test]
fn channel_priority_disabled_libsolv_c() {
    let repodata = vec![
        read_conda_forge_sparse_repo_data(),
        read_pytorch_sparse_repo_data(),
    ];

    solve_to_get_channel_of_spec::<rattler_solve::libsolv_c::Solver>(
        "pytorch-cpu=0.4.1=py36_cpu_1",
        "https://conda.anaconda.org/pytorch/",
        repodata,
        ChannelPriority::Disabled,
    );
}
