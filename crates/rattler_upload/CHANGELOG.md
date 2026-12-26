# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.18.2](https://github.com/conda/rattler/compare/rattler_upload-v0.18.1...rattler_upload-v0.18.2) - 2026-12-26

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_networking, rattler_s3

## [0.18.1](https://github.com/conda/rattler/compare/rattler_upload-v0.18.0...rattler_upload-v0.18.1) - 2026-12-17

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming, rattler_s3

## [0.18.0](https://github.com/conda/rattler/compare/rattler_upload-v0.17.4...rattler_upload-v0.18.0) - 2026-12-16

### Added

- [**breaking**] update opendal to 0.60 and reqsign to v4 ([#3373](https://github.com/conda/rattler/pull/3373))

## [0.17.4](https://github.com/conda/rattler/compare/rattler_upload-v0.17.3...rattler_upload-v0.17.4) - 2026-12-14

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming, rattler_s3

## [0.17.3](https://github.com/conda/rattler/compare/rattler_upload-v0.17.2...rattler_upload-v0.17.3) - 2026-12-10

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming, rattler_s3

## [0.17.2](https://github.com/conda/rattler/compare/rattler_upload-v0.17.1...rattler_upload-v0.17.2) - 2026-12-10

### Other

- replace serde_yaml with yaml-serde ([#3147](https://github.com/conda/rattler/pull/3147))

## [0.17.1](https://github.com/conda/rattler/compare/rattler_upload-v0.17.0...rattler_upload-v0.17.1) - 2026-12-03

### Other

- update Cargo.toml dependencies

## [0.17.0](https://github.com/conda/rattler/compare/rattler_upload-v0.16.0...rattler_upload-v0.17.0) - 2026-12-02

### Added

- *(upload)* add --skip-existing to artifactory upload ([#1617](https://github.com/conda/rattler/pull/1617)) ([#3203](https://github.com/conda/rattler/pull/3203))
- *(upload)* add --skip-existing to cloudsmith upload ([#1617](https://github.com/conda/rattler/pull/1617)) ([#3204](https://github.com/conda/rattler/pull/3204))
- *(upload)* [**breaking**] add --skip-existing to s3 upload ([#1617](https://github.com/conda/rattler/pull/1617)) ([#3190](https://github.com/conda/rattler/pull/3190))
- *(upload)* add --skip-existing to quetz upload ([#1617](https://github.com/conda/rattler/pull/1617)) ([#3201](https://github.com/conda/rattler/pull/3201))

### Fixed

- *(rattler_upload)* fix Cloudsmith multipart upload for packages >= 100 MiB ([#3149](https://github.com/conda/rattler/pull/3149)) ([#3198](https://github.com/conda/rattler/pull/3198))

### Other

- *(ci)* Update dependency rust-src to ~=1.100.0 ([#3259](https://github.com/conda/rattler/pull/3259))
- remove unused dependencies ([#3217](https://github.com/conda/rattler/pull/3217))

## [0.16.0](https://github.com/conda/rattler/compare/rattler_upload-v0.15.6...rattler_upload-v0.16.0) - 2026-11-16

### Added

- *(upload)* add --skip-existing to anaconda upload ([#1617](https://github.com/conda/rattler/pull/1617)) ([#3160](https://github.com/conda/rattler/pull/3160))

## [0.15.6](https://github.com/conda/rattler/compare/rattler_upload-v0.15.5...rattler_upload-v0.15.6) - 2026-11-12

### Other

- updated the following local packages: rattler_conda_types, rattler_solve, rattler_config, rattler_networking, rattler_package_streaming, rattler_s3

## [0.15.5](https://github.com/conda/rattler/compare/rattler_upload-v0.15.4...rattler_upload-v0.15.5) - 2026-11-06

### Other

- updated the following local packages: rattler_conda_types, rattler_solve, rattler_config, rattler_networking, rattler_package_streaming, rattler_s3

## [0.15.4](https://github.com/conda/rattler/compare/rattler_upload-v0.15.3...rattler_upload-v0.15.4) - 2026-11-04

### Other

- updated the following local packages: rattler_conda_types, rattler_solve, rattler_config, rattler_networking, rattler_package_streaming, rattler_s3

## [0.15.3](https://github.com/conda/rattler/compare/rattler_upload-v0.15.2...rattler_upload-v0.15.3) - 2026-11-02

### Other

- updated the following local packages: rattler_config, rattler_networking, rattler_package_streaming, rattler_s3

## [0.15.2](https://github.com/conda/rattler/compare/rattler_upload-v0.15.1...rattler_upload-v0.15.2) - 2026-10-30

### Other

- bump rust to 1.99.0 ([#3030](https://github.com/conda/rattler/pull/3030))

## [0.15.1](https://github.com/conda/rattler/compare/rattler_upload-v0.15.0...rattler_upload-v0.15.1) - 2026-10-30

### Other

- updated the following local packages: rattler_package_streaming, rattler_solve

## [0.15.0](https://github.com/conda/rattler/compare/rattler_upload-v0.14.1...rattler_upload-v0.15.0) - 2026-10-28

### Added

- *(upload)* support `--force` (republish) in cloudsmith upload ([#2461](https://github.com/conda/rattler/pull/2461)) ([#2984](https://github.com/conda/rattler/pull/2984))

## [0.14.1](https://github.com/conda/rattler/compare/rattler_upload-v0.14.0...rattler_upload-v0.14.1) - 2026-10-27

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming, rattler_solve, rattler_config, rattler_s3

## [0.14.0](https://github.com/conda/rattler/compare/rattler_upload-v0.13.5...rattler_upload-v0.14.0) - 2026-10-23

### Changed

- **BREAKING:** `S3Opts::credentials` is a `rattler_s3` 0.4 `S3CredentialsOpts` ([#2979](https://github.com/conda/rattler/pull/2979))

### Fixed

- update sigstore to 0.15.1 and fix cargo audit findings ([#2977](https://github.com/conda/rattler/pull/2977))

### Other

- bump opendal to 0.59 ([#2979](https://github.com/conda/rattler/pull/2979))

## [0.13.5](https://github.com/conda/rattler/compare/rattler_upload-v0.13.4...rattler_upload-v0.13.5) - 2026-10-16

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_solve, rattler_config, rattler_networking, rattler_s3

## [0.13.4](https://github.com/conda/rattler/compare/rattler_upload-v0.13.3...rattler_upload-v0.13.4) - 2026-10-13

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming, rattler_solve, rattler_config, rattler_s3

## [0.13.3](https://github.com/conda/rattler/compare/rattler_upload-v0.13.2...rattler_upload-v0.13.3) - 2026-10-09

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.13.2](https://github.com/conda/rattler/compare/rattler_upload-v0.13.1...rattler_upload-v0.13.2) - 2026-10-07

### Other

- updated the following local packages: rattler_solve

## [0.13.1](https://github.com/conda/rattler/compare/rattler_upload-v0.13.0...rattler_upload-v0.13.1) - 2026-10-07

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_solve, rattler_config, rattler_package_streaming, rattler_s3

## [0.13.0](https://github.com/conda/rattler/compare/rattler_upload-v0.12.2...rattler_upload-v0.13.0) - 2026-10-06

### Added

- *(auth)* [**breaking**] Add RFC 8693 workload-identity login ([#2897](https://github.com/conda/rattler/pull/2897))

## [0.12.2](https://github.com/conda/rattler/compare/rattler_upload-v0.12.1...rattler_upload-v0.12.2) - 2026-10-05

### Added

- add rattler_virtual_package_detectors ([#2863](https://github.com/conda/rattler/pull/2863))

## [0.12.1](https://github.com/conda/rattler/compare/rattler_upload-v0.12.0...rattler_upload-v0.12.1) - 2026-10-05

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_solve, rattler_package_streaming, rattler_s3

## [0.12.0](https://github.com/conda/rattler/compare/rattler_upload-v0.11.0...rattler_upload-v0.12.0) - 2026-09-29

### Added

- *(sigstore)* add FulcioCiClaims from `1.3.6.1.4.1.57264.1` ([#2844](https://github.com/conda/rattler/pull/2844))

### Other

- *(index)* [**breaking**] build S3 operators from `S3CredentialSource` ([#2847](https://github.com/conda/rattler/pull/2847))
- [**breaking**] rename Platform to Subdir and validate names against CEP 26 ([#2787](https://github.com/conda/rattler/pull/2787))

## [0.11.0](https://github.com/conda/rattler/compare/rattler_upload-v0.10.9...rattler_upload-v0.11.0) - 2026-09-23

### Added

- add standalone Sigstore attestation verification ([#2794](https://github.com/conda/rattler/pull/2794))
- Add attestations to PackageRecord and rattler-index/upload ([#2773](https://github.com/conda/rattler/pull/2773))

### Fixed

- respect force option when uploading to Quetz ([#2816](https://github.com/conda/rattler/pull/2816))

## [0.10.9](https://github.com/conda/rattler/compare/rattler_upload-v0.10.8...rattler_upload-v0.10.9) - 2026-09-17

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.10.8](https://github.com/conda/rattler/compare/rattler_upload-v0.10.7...rattler_upload-v0.10.8) - 2026-09-08

### Other

- updated the following local packages: rattler_solve

## [0.10.7](https://github.com/conda/rattler/compare/rattler_upload-v0.10.6...rattler_upload-v0.10.7) - 2026-09-04

### Other

- updated the following local packages: rattler_package_streaming, rattler_solve

## [0.10.6](https://github.com/conda/rattler/compare/rattler_upload-v0.10.5...rattler_upload-v0.10.6) - 2026-08-27

### Other

- updated the following local packages: rattler_redaction, rattler_package_streaming, rattler_solve, rattler_conda_types, rattler_config, rattler_networking, rattler_s3

## [0.10.5](https://github.com/conda/rattler/compare/rattler_upload-v0.10.4...rattler_upload-v0.10.5) - 2026-08-26

### Other

- updated the following local packages: rattler_redaction, rattler_conda_types, rattler_config, rattler_package_streaming, rattler_solve, rattler_networking, rattler_s3

## [0.10.4](https://github.com/conda/rattler/compare/rattler_upload-v0.10.3...rattler_upload-v0.10.4) - 2026-08-21

### Other

- updated the following local packages: rattler_redaction, rattler_conda_types, rattler_config, rattler_package_streaming, rattler_networking, rattler_solve, rattler_s3

## [0.10.3](https://github.com/conda/rattler/compare/rattler_upload-v0.10.2...rattler_upload-v0.10.3) - 2026-08-15

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_config, rattler_package_streaming, rattler_solve, rattler_s3

## [0.10.2](https://github.com/conda/rattler/compare/rattler_upload-v0.10.1...rattler_upload-v0.10.2) - 2026-08-11

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.10.1](https://github.com/conda/rattler/compare/rattler_upload-v0.10.0...rattler_upload-v0.10.1) - 2026-07-28

### Other

- updated the following local packages: rattler_solve

## [0.10.0](https://github.com/conda/rattler/compare/rattler_upload-v0.9.0...rattler_upload-v0.10.0) - 2026-07-24

### Added

- *(rattler_upload)* support basic Artifactory auth again ([#2595](https://github.com/conda/rattler/pull/2595))

## [0.9.0](https://github.com/conda/rattler/compare/rattler_upload-v0.8.3...rattler_upload-v0.9.0) - 2026-07-14

### Fixed

- *(upload)* surface server response body in prefix.dev upload errors ([#2592](https://github.com/conda/rattler/pull/2592))

## [0.8.3](https://github.com/conda/rattler/compare/rattler_upload-v0.8.2...rattler_upload-v0.8.3) - 2026-07-09

### Fixed

- add missing opendal feature ([#2550](https://github.com/conda/rattler/pull/2550))

## [0.8.2](https://github.com/conda/rattler/compare/rattler_upload-v0.8.1...rattler_upload-v0.8.2) - 2026-06-26

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming, rattler_s3

## [0.8.1](https://github.com/conda/rattler/compare/rattler_upload-v0.8.0...rattler_upload-v0.8.1) - 2026-06-17

### Other

- update opendal and upload concurrently ([#2518](https://github.com/conda/rattler/pull/2518))

## [0.8.0](https://github.com/conda/rattler/compare/rattler_upload-v0.7.4...rattler_upload-v0.8.0) - 2026-06-17

### Added

- [**breaking**] challenge-reactive AuthChallengeMiddleware with prefix.dev OIDC wiring ([#2504](https://github.com/conda/rattler/pull/2504))

### Other

- update, and use latest sigstore ([#2516](https://github.com/conda/rattler/pull/2516))

## [0.7.4](https://github.com/conda/rattler/compare/rattler_upload-v0.7.3...rattler_upload-v0.7.4) - 2026-06-09

### Other

- update Cargo.toml dependencies

## [0.7.3](https://github.com/conda/rattler/compare/rattler_upload-v0.7.2...rattler_upload-v0.7.3) - 2026-06-02

### Other

- update sigstore-rust ([#2431](https://github.com/conda/rattler/pull/2431))
- update some crates (sigstore, md5, sha2, ...) ([#2444](https://github.com/conda/rattler/pull/2444))

## [0.7.2](https://github.com/conda/rattler/compare/rattler_upload-v0.7.1...rattler_upload-v0.7.2) - 2026-05-19

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.7.1](https://github.com/conda/rattler/compare/rattler_upload-v0.7.0...rattler_upload-v0.7.1) - 2026-05-19

### Added

- channel index options (TOML) for `rattler-index` ([#2390](https://github.com/conda/rattler/pull/2390))
- add trusted publisher middleware in rattler_networking ([#2426](https://github.com/conda/rattler/pull/2426))

## [0.7.0](https://github.com/conda/rattler/compare/rattler_upload-v0.6.1...rattler_upload-v0.7.0) - 2026-05-13

### Other

- bump Rust edition to 2024 ([#2429](https://github.com/conda/rattler/pull/2429))
- remove reqwest 0.12 ([#2427](https://github.com/conda/rattler/pull/2427))
- upgrade reqwest to 0.13 and bump related crates ([#2419](https://github.com/conda/rattler/pull/2419))
- Use resolved credentials, like in rattler_index ([#2422](https://github.com/conda/rattler/pull/2422))

## [0.6.1](https://github.com/conda/rattler/compare/rattler_upload-v0.6.0...rattler_upload-v0.6.1) - 2026-05-07

### Added

- add oauth default login ([#2402](https://github.com/conda/rattler/pull/2402))

## [0.6.0](https://github.com/conda/rattler/compare/rattler_upload-v0.5.8...rattler_upload-v0.6.0) - 2026-05-01

### Added

- [**breaking**] lockfile v7 ([#2348](https://github.com/conda/rattler/pull/2348))

## [0.5.8](https://github.com/conda/rattler/compare/rattler_upload-v0.5.7...rattler_upload-v0.5.8) - 2026-04-30

### Fixed

- skip existing upload to prefix ([#2378](https://github.com/conda/rattler/pull/2378))

### Other

- Added a getting started explainer to README ([#2334](https://github.com/conda/rattler/pull/2334))

## [0.5.7](https://github.com/conda/rattler/compare/rattler_upload-v0.5.6...rattler_upload-v0.5.7) - 2026-04-13

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming, rattler_config, rattler_solve, rattler_s3

## [0.5.6](https://github.com/conda/rattler/compare/rattler_upload-v0.5.5...rattler_upload-v0.5.6) - 2026-04-08

### Fixed

- fail when uploading with --generate-attestation and api key ([#2313](https://github.com/conda/rattler/pull/2313))

## [0.5.5](https://github.com/conda/rattler/compare/rattler_upload-v0.5.4...rattler_upload-v0.5.5) - 2026-04-07

### Other

- updated the following local packages: rattler_conda_types, rattler_solve, rattler_config, rattler_networking, rattler_package_streaming, rattler_s3

## [0.5.4](https://github.com/conda/rattler/compare/rattler_upload-v0.5.3...rattler_upload-v0.5.4) - 2026-03-27

### Other

- updated the following local packages: rattler_solve

## [0.5.3](https://github.com/conda/rattler/compare/rattler_upload-v0.5.2...rattler_upload-v0.5.3) - 2026-03-25

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.5.2](https://github.com/conda/rattler/compare/rattler_upload-v0.5.1...rattler_upload-v0.5.2) - 2026-03-20

### Added

- *(rattler_upload)* add Cloudsmith upload target ([#2233](https://github.com/conda/rattler/pull/2233))

## [0.5.1](https://github.com/conda/rattler/compare/rattler_upload-v0.5.0...rattler_upload-v0.5.1) - 2026-03-18

### Other

- update Cargo.toml dependencies

## [0.5.0](https://github.com/conda/rattler/compare/rattler_upload-v0.4.15...rattler_upload-v0.5.0) - 2026-03-16

### Fixed

- upload token matching for anaconda.org ([#2231](https://github.com/conda/rattler/pull/2231))

### Other

- *(upload)* [**breaking**] add proper errors and tests to rattler upload  ([#2157](https://github.com/conda/rattler/pull/2157))

## [0.4.15](https://github.com/conda/rattler/compare/rattler_upload-v0.4.14...rattler_upload-v0.4.15) - 2026-02-25

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_config, rattler_package_streaming, rattler_solve, rattler_s3

## [0.4.14](https://github.com/conda/rattler/compare/rattler_upload-v0.4.13...rattler_upload-v0.4.14) - 2026-02-20

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.4.13](https://github.com/conda/rattler/compare/rattler_upload-v0.4.12...rattler_upload-v0.4.13) - 2026-02-19

### Other

- Typo and clippy fixes ([#2047](https://github.com/conda/rattler/pull/2047))

## [0.4.12](https://github.com/conda/rattler/compare/rattler_upload-v0.4.11...rattler_upload-v0.4.12) - 2026-02-10

### Other

- updated the following local packages: rattler_package_streaming

## [0.4.11](https://github.com/conda/rattler/compare/rattler_upload-v0.4.10...rattler_upload-v0.4.11) - 2026-02-04

### Fixed

- OIDC ambient token detection with sigstore-rust 0.6.1 ([#2017](https://github.com/conda/rattler/pull/2017))

### Other

- *(ci)* ensure rustls is not used when using native-tls ([#2024](https://github.com/conda/rattler/pull/2024))

## [0.4.10](https://github.com/conda/rattler/compare/rattler_upload-v0.4.9...rattler_upload-v0.4.10) - 2026-01-22

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.4.9](https://github.com/baszalmstra/rattler/compare/rattler_upload-v0.4.8...rattler_upload-v0.4.9) - 2026-01-22

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.4.8](https://github.com/conda/rattler/compare/rattler_upload-v0.4.7...rattler_upload-v0.4.8) - 2026-01-22

### Added

- add support for `packages.whl` and wheel archives types ([#1988](https://github.com/conda/rattler/pull/1988))

### Other

- Run `cargo clippy --fix` (from nightly) ([#1992](https://github.com/conda/rattler/pull/1992))

## [0.4.7](https://github.com/conda/rattler/compare/rattler_upload-v0.4.6...rattler_upload-v0.4.7) - 2025-12-18

### Added

- integrate sigstore-sign for automatic signing of attestations ([#1897](https://github.com/conda/rattler/pull/1897))

### Other

- update README.md with new banner image ([#1926](https://github.com/conda/rattler/pull/1926))

## [0.4.6](https://github.com/conda/rattler/compare/rattler_upload-v0.4.5...rattler_upload-v0.4.6) - 2025-12-08

### Added

- add `--force` to prefix.dev upload and improve function signatures ([#1907](https://github.com/conda/rattler/pull/1907))
- add gitlab CI for trusted publishing ([#1904](https://github.com/conda/rattler/pull/1904))

## [0.4.5](https://github.com/conda/rattler/compare/rattler_upload-v0.4.4...rattler_upload-v0.4.5) - 2025-11-27

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_solve, rattler_s3, rattler_config, rattler_package_streaming

## [0.4.4](https://github.com/conda/rattler/compare/rattler_upload-v0.4.3...rattler_upload-v0.4.4) - 2025-11-25

### Other

- updated the following local packages: rattler_conda_types, rattler_solve, rattler_config, rattler_networking, rattler_package_streaming, rattler_s3

## [0.4.3](https://github.com/conda/rattler/compare/rattler_upload-v0.4.2...rattler_upload-v0.4.3) - 2025-11-22

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_solve, rattler_config, rattler_networking, rattler_s3

## [0.4.2](https://github.com/conda/rattler/compare/rattler_upload-v0.4.1...rattler_upload-v0.4.2) - 2025-11-20

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.4.1](https://github.com/conda/rattler/compare/rattler_upload-v0.4.0...rattler_upload-v0.4.1) - 2025-11-19

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.4.0](https://github.com/conda/rattler/compare/rattler_upload-v0.3.10...rattler_upload-v0.4.0) - 2025-11-13

### Added

- expose crate features on docs.rs ([#1835](https://github.com/conda/rattler/pull/1835))
- cleanup upload CLI structs ([#1807](https://github.com/conda/rattler/pull/1807))
- create attestations on upload with cosign ([#1679](https://github.com/conda/rattler/pull/1679))

## [0.3.10](https://github.com/conda/rattler/compare/rattler_upload-v0.3.9...rattler_upload-v0.3.10) - 2025-10-28

### Other

- updated the following local packages: rattler_conda_types, rattler_solve, rattler_config, rattler_networking, rattler_package_streaming, rattler_s3

## [0.3.9](https://github.com/conda/rattler/compare/rattler_upload-v0.3.8...rattler_upload-v0.3.9) - 2025-10-25

### Other

- updated the following local packages: rattler_package_streaming

## [0.3.8](https://github.com/conda/rattler/compare/rattler_upload-v0.3.7...rattler_upload-v0.3.8) - 2025-10-18

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_config, rattler_networking, rattler_solve, rattler_s3

## [0.3.7](https://github.com/conda/rattler/compare/rattler_upload-v0.3.6...rattler_upload-v0.3.7) - 2025-10-17

### Other

- updated the following local packages: rattler_digest, rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.3.6](https://github.com/conda/rattler/compare/rattler_upload-v0.3.5...rattler_upload-v0.3.6) - 2025-10-14

### Other

- updated the following local packages: rattler_digest, rattler_conda_types, rattler_networking, rattler_config, rattler_package_streaming, rattler_solve, rattler_s3

## [0.3.5](https://github.com/conda/rattler/compare/rattler_upload-v0.3.4...rattler_upload-v0.3.5) - 2025-10-13

### Other

- small bearer token improvements ([#1727](https://github.com/conda/rattler/pull/1727))

## [0.3.4](https://github.com/conda/rattler/compare/rattler_upload-v0.3.3...rattler_upload-v0.3.4) - 2025-10-07

### Added

- *(upload)* attach hashes to uploaded packages ([#1705](https://github.com/conda/rattler/pull/1705))

## [0.3.3](https://github.com/conda/rattler/compare/rattler_upload-v0.3.2...rattler_upload-v0.3.3) - 2025-10-03

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.3.2](https://github.com/conda/rattler/compare/rattler_upload-v0.3.1...rattler_upload-v0.3.2) - 2025-09-30

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_config, rattler_package_streaming, rattler_solve, rattler_s3

## [0.3.1](https://github.com/conda/rattler/compare/rattler_upload-v0.3.0...rattler_upload-v0.3.1) - 2025-09-05

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve, rattler_s3

## [0.3.0](https://github.com/conda/rattler/compare/rattler_upload-v0.2.1...rattler_upload-v0.3.0) - 2025-09-04

### Added

- derive default credentials from aws sdk ([#1629](https://github.com/conda/rattler/pull/1629))

## [0.2.1](https://github.com/conda/rattler/compare/rattler_upload-v0.2.0...rattler_upload-v0.2.1) - 2025-09-02

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve

## [0.2.0](https://github.com/conda/rattler/compare/rattler_upload-v0.1.5...rattler_upload-v0.2.0) - 2025-08-22

### Added

- update `UploadOpts` and `get_auth_store` ([#1575](https://github.com/conda/rattler/pull/1575))

## [0.1.5](https://github.com/conda/rattler/compare/rattler_upload-v0.1.4...rattler_upload-v0.1.5) - 2025-08-15

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_networking, rattler_package_streaming, rattler_solve

## [0.1.4](https://github.com/conda/rattler/compare/rattler_upload-v0.1.3...rattler_upload-v0.1.4) - 2025-08-12

### Other

- *(ci)* Update Rust crate opendal to 0.54.0 ([#1566](https://github.com/conda/rattler/pull/1566))

## [0.1.3](https://github.com/conda/rattler/compare/rattler_upload-v0.1.2...rattler_upload-v0.1.3) - 2025-07-28

### Other

- updated the following local packages: rattler_package_streaming

## [0.1.2](https://github.com/conda/rattler/compare/rattler_upload-v0.1.1...rattler_upload-v0.1.2) - 2025-07-23

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_solve, rattler_networking, rattler_package_streaming

## [0.1.1](https://github.com/conda/rattler/compare/rattler_upload-v0.1.0...rattler_upload-v0.1.1) - 2025-07-21

### Other

- updated the following local packages: rattler_digest, rattler_conda_types, rattler_config, rattler_package_streaming, rattler_solve, rattler_networking

## [0.1.0](https://github.com/conda/rattler/releases/tag/rattler_upload-v0.1.0) - 2025-07-09

### Added

- better readme ([#118](https://github.com/conda/rattler/pull/118))
- replace zulip with discord ([#116](https://github.com/conda/rattler/pull/116))
- move all conda types to separate crate

### Fixed

- *(ci)* run pre-commit-run for all files ([#1481](https://github.com/conda/rattler/pull/1481))
- added missing hyphen to relative url linking to what-is-conda section in README.md ([#1192](https://github.com/conda/rattler/pull/1192))
- typos ([#849](https://github.com/conda/rattler/pull/849))
- move more links to the conda org from conda-incubator ([#816](https://github.com/conda/rattler/pull/816))
- use conda-incubator
- add python docs badge
- typo libsolve -> libsolv ([#164](https://github.com/conda/rattler/pull/164))
- change urls from baszalmstra to mamba-org
- build badge

### Other

- move upload from `rattler-build` to `rattler` ([#1386](https://github.com/conda/rattler/pull/1386))
- update npm name ([#1368](https://github.com/conda/rattler/pull/1368))
- update readme ([#1364](https://github.com/conda/rattler/pull/1364))
- Fix badge style ([#1110](https://github.com/conda/rattler/pull/1110))
- fix anchor link ([#1035](https://github.com/conda/rattler/pull/1035))
- change links from conda-incubator to conda ([#813](https://github.com/conda/rattler/pull/813))
- update banner ([#808](https://github.com/conda/rattler/pull/808))
- update README.md
- add pixi badge ([#563](https://github.com/conda/rattler/pull/563))
- update installation gif
- update banner image
- address issue #282 ([#283](https://github.com/conda/rattler/pull/283))
- Add an image to Readme ([#203](https://github.com/conda/rattler/pull/203))
- Improve getting started with a micromamba environment. ([#163](https://github.com/conda/rattler/pull/163))
- Misc/update readme ([#66](https://github.com/conda/rattler/pull/66))
- update readme
- layout the vision a little bit better
- *(docs)* add build badge
- matchspec parsing
