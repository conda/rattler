# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.9.0](https://github.com/conda/rattler/compare/rattler-bin-v0.8.0...rattler-bin-v0.9.0) - 2026-12-19

### Fixed

- *(conda-types)* [**breaking**] harden paths in paths.json and enforce normalization ([#3400](https://github.com/conda/rattler/pull/3400))

## [0.8.0](https://github.com/conda/rattler/compare/rattler-bin-v0.7.3...rattler-bin-v0.8.0) - 2026-12-17

### Added

- *(conda_version)* [**breaking**] add strict and lenient parse modes to versions ([#3399](https://github.com/conda/rattler/pull/3399))

## [0.7.3](https://github.com/conda/rattler/compare/rattler-bin-v0.7.2...rattler-bin-v0.7.3) - 2026-12-16

### Fixed

- retry interrupted package downloads and stop stalling cold-cache mounts ([#3379](https://github.com/conda/rattler/pull/3379))

## [0.7.2](https://github.com/conda/rattler/compare/rattler-bin-v0.7.1...rattler-bin-v0.7.2) - 2026-12-14

### Other

- update Cargo.lock dependencies

## [0.7.1](https://github.com/conda/rattler/compare/rattler-bin-v0.7.0...rattler-bin-v0.7.1) - 2026-12-10

### Other

- updated the following local packages: rattler_config, rattler_networking, rattler_cache, rattler_package_streaming, rattler, rattler_repodata_gateway, rattler_upload, rattler_vfs, rattler_virtual_package_detectors

## [0.7.0](https://github.com/conda/rattler/compare/rattler-bin-v0.6.1...rattler-bin-v0.7.0) - 2026-12-10

### Added

- [**breaking**] configure multichannels by name ([#3230](https://github.com/conda/rattler/pull/3230))

## [0.6.1](https://github.com/conda/rattler/compare/rattler-bin-v0.6.0...rattler-bin-v0.6.1) - 2026-12-04

### Other

- update Cargo.lock dependencies

## [0.6.0](https://github.com/conda/rattler/compare/rattler-bin-v0.5.19...rattler-bin-v0.6.0) - 2026-12-03

### Other

- [**breaking**] update jiff to 1.0 and sigstore-rust to 0.18.0 ([#3260](https://github.com/conda/rattler/pull/3260))

## [0.5.19](https://github.com/conda/rattler/compare/rattler-bin-v0.5.18...rattler-bin-v0.5.19) - 2026-12-02

### Other

- *(ci)* Update dependency rust-src to ~=1.100.0 ([#3259](https://github.com/conda/rattler/pull/3259))
- remove unused dependencies ([#3217](https://github.com/conda/rattler/pull/3217))

## [0.5.18](https://github.com/conda/rattler/compare/rattler-bin-v0.5.17...rattler-bin-v0.5.18) - 2026-11-16

### Other

- update Cargo.lock dependencies

## [0.5.17](https://github.com/conda/rattler/compare/rattler-bin-v0.5.16...rattler-bin-v0.5.17) - 2026-11-12

### Other

- *(exec)* faster `--dematerialized` environments with a writable overlay ([#3139](https://github.com/conda/rattler/pull/3139))

## [0.5.16](https://github.com/conda/rattler/compare/rattler-bin-v0.5.15...rattler-bin-v0.5.16) - 2026-11-06

### Added

- *(rattler_solve)* add version-first channel priority, matching conda's disabled sort order ([#2974](https://github.com/conda/rattler/pull/2974))
- *(exec)* mount temporary environments via rattler_vfs ([#2618](https://github.com/conda/rattler/pull/2618))

## [0.5.15](https://github.com/conda/rattler/compare/rattler-bin-v0.5.14...rattler-bin-v0.5.15) - 2026-11-04

### Other

- update Cargo.lock dependencies

## [0.5.14](https://github.com/conda/rattler/compare/rattler-bin-v0.5.13...rattler-bin-v0.5.14) - 2026-11-02

### Other

- *(rattler_vfs)* ergonomics, typed errors & perf ([#2808](https://github.com/conda/rattler/pull/2808))

## [0.5.13](https://github.com/conda/rattler/compare/rattler-bin-v0.5.12...rattler-bin-v0.5.13) - 2026-10-30

### Other

- update Cargo.lock dependencies

## [0.5.12](https://github.com/conda/rattler/compare/rattler-bin-v0.5.11...rattler-bin-v0.5.12) - 2026-10-30

### Other

- update Cargo.lock dependencies

## [0.5.11](https://github.com/conda/rattler/compare/rattler-bin-v0.5.10...rattler-bin-v0.5.11) - 2026-10-28

### Other

- update Cargo.lock dependencies

## [0.5.10](https://github.com/conda/rattler/compare/rattler-bin-v0.5.9...rattler-bin-v0.5.10) - 2026-10-27

### Other

- update Cargo.lock dependencies

## [0.5.9](https://github.com/conda/rattler/compare/rattler-bin-v0.5.8...rattler-bin-v0.5.9) - 2026-10-23

### Added

- add rattler_vfs crate ([#2566](https://github.com/conda/rattler/pull/2566))

## [0.5.8](https://github.com/conda/rattler/compare/rattler-bin-v0.5.7...rattler-bin-v0.5.8) - 2026-10-16

### Added

- *(rattler-bin)* Add OSC8 terminal links ([#2845](https://github.com/conda/rattler/pull/2845))

## [0.5.7](https://github.com/conda/rattler/compare/rattler-bin-v0.5.6...rattler-bin-v0.5.7) - 2026-10-13

### Other

- Add `BuildString` to rattler_conda_types ([#2430](https://github.com/conda/rattler/pull/2430))

## [0.5.6](https://github.com/conda/rattler/compare/rattler-bin-v0.5.5...rattler-bin-v0.5.6) - 2026-10-09

### Other

- updated the following local packages: rattler_networking, rattler, rattler_package_streaming, rattler_cache, rattler_solve, rattler_repodata_gateway, rattler_index, rattler_upload, rattler_virtual_package_detectors

## [0.5.5](https://github.com/conda/rattler/compare/rattler-bin-v0.5.4...rattler-bin-v0.5.5) - 2026-10-07

### Added

- *(solve)* Add exemptions to exclude-newer, deprecate package_cutoffs ([#2910](https://github.com/conda/rattler/pull/2910))

## [0.5.4](https://github.com/conda/rattler/compare/rattler-bin-v0.5.3...rattler-bin-v0.5.4) - 2026-10-07

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_cache, rattler_shell, rattler, rattler_solve, rattler_repodata_gateway, rattler_config, rattler_package_streaming, rattler_menuinst, rattler_sigstore, rattler_index, rattler_upload, rattler_virtual_package_detectors, rattler_virtual_packages

## [0.5.3](https://github.com/conda/rattler/compare/rattler-bin-v0.5.2...rattler-bin-v0.5.3) - 2026-10-06

### Other

- updated the following local packages: rattler_config, rattler_networking, rattler, rattler_upload, rattler_package_streaming, rattler_cache, rattler_solve, rattler_repodata_gateway, rattler_index, rattler_virtual_package_detectors

## [0.5.2](https://github.com/conda/rattler/compare/rattler-bin-v0.5.1...rattler-bin-v0.5.2) - 2026-10-05

### Added

- *(cli)* Run channel virtual package detectors in solve and create ([#2886](https://github.com/conda/rattler/pull/2886))
- add rattler_virtual_package_detectors ([#2863](https://github.com/conda/rattler/pull/2863))

### Added

- Run trusted channel virtual package detectors in `rattler solve` and `rattler create`, including offline operation and explicit overrides.

## [0.5.1](https://github.com/conda/rattler/compare/rattler-bin-v0.5.0...rattler-bin-v0.5.1) - 2026-10-05

### Added

- *(rattler-bin)* accept multichannels in -c of solve and create ([#2883](https://github.com/conda/rattler/pull/2883))

### Fixed

- use CMake for aws-lc-sys in Conda builds to preserve jitterentropy's required optimization flags

## [0.5.0](https://github.com/conda/rattler/compare/rattler-bin-v0.4.1...rattler-bin-v0.5.0) - 2026-09-29

### Added

- *(rattler-bin)* support matchspecs in `rattler inspect` ([#2867](https://github.com/conda/rattler/pull/2867))
- *(sigstore)* add FulcioCiClaims from `1.3.6.1.4.1.57264.1` ([#2844](https://github.com/conda/rattler/pull/2844))

### Fixed

- *(rattler-bin)* ignore broken pipe in fetch-file and download ([#2874](https://github.com/conda/rattler/pull/2874))

### Other

- [**breaking**] rename Platform to Subdir and validate names against CEP 26 ([#2787](https://github.com/conda/rattler/pull/2787))

## [0.4.1](https://github.com/conda/rattler/compare/rattler-bin-v0.4.0...rattler-bin-v0.4.1) - 2026-09-23

### Added

- *(rattler_solve)* Use indexed_timestamp in exclude-newer ([#2798](https://github.com/conda/rattler/pull/2798))
- *(rattler-bin)* add `rattler skill` command that prints an agent skill ([#2820](https://github.com/conda/rattler/pull/2820))
- integrate Sigstore verification into installation ([#2795](https://github.com/conda/rattler/pull/2795))
- add standalone Sigstore attestation verification ([#2794](https://github.com/conda/rattler/pull/2794))
- Add duration support and cutoff support for exclude-newer ([#2801](https://github.com/conda/rattler/pull/2801))

### Fixed

- Invalid snapshot ([#2835](https://github.com/conda/rattler/pull/2835))

## [0.4.0](https://github.com/conda/rattler/compare/rattler-bin-v0.3.0...rattler-bin-v0.4.0) - 2026-09-17

### Added

- *(rattler-bin)* [**breaking**] add output formats to solve and list ([#2780](https://github.com/conda/rattler/pull/2780))

### Fixed

- *(rattler-bin)* HTTP timeouts and retries, S3 config, safer downloads, list fixes ([#2779](https://github.com/conda/rattler/pull/2779))

### Other

- [**breaking**] remove Platform::Unknown, make Platform::current() return Option ([#2786](https://github.com/conda/rattler/pull/2786))

## [0.3.0](https://github.com/conda/rattler/compare/rattler-bin-v0.2.13...rattler-bin-v0.3.0) - 2026-09-08

### Added

- *(rattler-bin)* [**breaking**] add output formats to search and whoneeds ([#2767](https://github.com/conda/rattler/pull/2767))
- Support remote URLs in inject, fetch-file, and inspect commands ([#2538](https://github.com/conda/rattler/pull/2538))

### Fixed

- Automatically disable sharded in whoneeds queries ([#2776](https://github.com/conda/rattler/pull/2776))

### Other

- *(rattler-bin)* share gateway construction and table rendering ([#2775](https://github.com/conda/rattler/pull/2775))
- *(rattler-bin)* CLI output snapshot tests, dependency cleanup, solve warnings ([#2766](https://github.com/conda/rattler/pull/2766))

## [0.2.13](https://github.com/conda/rattler/compare/rattler-bin-v0.2.12...rattler-bin-v0.2.13) - 2026-09-04

### Added

- add repodata whoneeds for reverse dependency lookup ([#2738](https://github.com/conda/rattler/pull/2738))
- *(rattler-bin)* extend inspect with about, run exports, sizes and --json ([#2760](https://github.com/conda/rattler/pull/2760))
- *(rattler-bin)* add --constraint flag to rattler solve ([#2761](https://github.com/conda/rattler/pull/2761))
- *(rattler-bin)* add `compare-packages`, `search --urls-only` ([#2752](https://github.com/conda/rattler/pull/2752))

### Other

- *(rattler-bin)* honor configured download concurrency ([#2762](https://github.com/conda/rattler/pull/2762))
- extract packages on a blocking worker ([#2748](https://github.com/conda/rattler/pull/2748))

## [0.2.12](https://github.com/conda/rattler/compare/rattler-bin-v0.2.11...rattler-bin-v0.2.12) - 2026-08-27

### Added

- add `rattler info` subcommand ([#2732](https://github.com/conda/rattler/pull/2732))

## [0.2.11](https://github.com/conda/rattler/compare/rattler-bin-v0.2.10...rattler-bin-v0.2.11) - 2026-08-26

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_solve, rattler_repodata_gateway, rattler_index, rattler_networking, rattler_cache, rattler_shell, rattler_menuinst, rattler, rattler_upload, rattler_virtual_packages

## [0.2.10](https://github.com/conda/rattler/compare/rattler-bin-v0.2.9...rattler-bin-v0.2.10) - 2026-08-21

### Fixed

- resolve build backends from conda-forge without a version pin ([#2689](https://github.com/conda/rattler/pull/2689))

## [0.2.9](https://github.com/conda/rattler/compare/rattler-bin-v0.2.8...rattler-bin-v0.2.9) - 2026-08-15

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_repodata_gateway, rattler_package_streaming, rattler_cache, rattler_shell, rattler_menuinst, rattler, rattler_solve, rattler_index, rattler_upload, rattler_virtual_packages

## [0.2.8](https://github.com/conda/rattler/compare/rattler-bin-v0.2.7...rattler-bin-v0.2.8) - 2026-08-11

### Added

- Improve `rattler solve` output ([#2644](https://github.com/conda/rattler/pull/2644))

### Fixed

- follow the OCI registry's WWW-Authenticate challenge ([#2628](https://github.com/conda/rattler/pull/2628))

### Other

- speed up CUDA virtual package detection ([#2568](https://github.com/conda/rattler/pull/2568))
- unblock pixi setup and source package builds ([#2642](https://github.com/conda/rattler/pull/2642))

## [0.2.7](https://github.com/conda/rattler/compare/rattler-bin-v0.2.6...rattler-bin-v0.2.7) - 2026-08-03

### Other

- updated the following local packages: rattler_index, rattler_shell, rattler_menuinst, rattler

## [0.2.6](https://github.com/conda/rattler/compare/rattler-bin-v0.2.5...rattler-bin-v0.2.6) - 2026-07-28

### Other

- updated the following local packages: rattler_solve, rattler_virtual_packages, rattler_upload

## [0.2.5](https://github.com/conda/rattler/compare/rattler-bin-v0.2.4...rattler-bin-v0.2.5) - 2026-07-24

### Other

- update Cargo.lock dependencies

## [0.2.4](https://github.com/conda/rattler/compare/rattler-bin-v0.2.3...rattler-bin-v0.2.4) - 2026-07-14

### Other

- update Cargo.toml dependencies

## [0.2.3](https://github.com/conda/rattler/compare/rattler-bin-v0.2.2...rattler-bin-v0.2.3) - 2026-07-09

### Added

- support CEP-42 in gateway ([#2462](https://github.com/conda/rattler/pull/2462))

## [0.2.2](https://github.com/conda/rattler/compare/rattler-bin-v0.2.1...rattler-bin-v0.2.2) - 2026-06-26

### Added

- add offline mode to rattler CLI ([#2537](https://github.com/conda/rattler/pull/2537))
- add solve command and create platform option ([#2528](https://github.com/conda/rattler/pull/2528))

## [0.2.1](https://github.com/conda/rattler/compare/rattler-bin-v0.2.0...rattler-bin-v0.2.1) - 2026-06-17

### Other

- update Cargo.lock dependencies

## [0.2.0](https://github.com/conda/rattler/compare/rattler-bin-v0.1.18...rattler-bin-v0.2.0) - 2026-06-17

### Added

- [**breaking**] challenge-reactive AuthChallengeMiddleware with prefix.dev OIDC wiring ([#2504](https://github.com/conda/rattler/pull/2504))
- improved logout experience ([#2457](https://github.com/conda/rattler/pull/2457))

## [0.1.18](https://github.com/conda/rattler/compare/rattler-bin-v0.1.17...rattler-bin-v0.1.18) - 2026-06-11

### Added

- Add JSON output support to search command ([#2500](https://github.com/conda/rattler/pull/2500))
- support CONDA_OVERRIDE_* in rattler cli ([#2496](https://github.com/conda/rattler/pull/2496))

## [0.1.17](https://github.com/conda/rattler/compare/rattler-bin-v0.1.16...rattler-bin-v0.1.17) - 2026-06-09

### Other

- standardise target prefix across commands ([#2311](https://github.com/conda/rattler/pull/2311))

## [0.1.16](https://github.com/conda/rattler/compare/rattler-bin-v0.1.15...rattler-bin-v0.1.16) - 2026-06-04

### Added

- rattler exec implementation ([#2463](https://github.com/conda/rattler/pull/2463))
- Add --limit to `rattler inspect` ([#2482](https://github.com/conda/rattler/pull/2482))
- add support for the brush shell ([#2480](https://github.com/conda/rattler/pull/2480))

## [0.1.15](https://github.com/conda/rattler/compare/rattler-bin-v0.1.14...rattler-bin-v0.1.15) - 2026-06-03

### Added

- *(rattler-bin)* Add inject-into-prefix and remove-from-prefix subcommands ([#2465](https://github.com/conda/rattler/pull/2465))

## [0.1.14](https://github.com/conda/rattler/compare/rattler-bin-v0.1.13...rattler-bin-v0.1.14) - 2026-06-03

### Other

- updated the following local packages: rattler_shell, rattler_menuinst, rattler

## [0.1.13](https://github.com/conda/rattler/compare/rattler-bin-v0.1.12...rattler-bin-v0.1.13) - 2026-06-02

### Other

- graduate extras, conditionals, and flags from experimental ([#2450](https://github.com/conda/rattler/pull/2450))
- replace `chrono` with `jiff` ([#1905](https://github.com/conda/rattler/pull/1905))
- update some crates (sigstore, md5, sha2, ...) ([#2444](https://github.com/conda/rattler/pull/2444))

## [0.1.12](https://github.com/conda/rattler/compare/rattler-bin-v0.1.11...rattler-bin-v0.1.12) - 2026-05-19

### Other

- updated the following local packages: rattler_conda_types, rattler, rattler_networking, rattler_package_streaming, rattler_cache, rattler_shell, rattler_menuinst, rattler_solve, rattler_repodata_gateway, rattler_upload, rattler_virtual_packages

## [0.1.11](https://github.com/conda/rattler/compare/rattler-bin-v0.1.10...rattler-bin-v0.1.11) - 2026-05-19

### Added

- channel index options (TOML) for `rattler-index` ([#2390](https://github.com/conda/rattler/pull/2390))
- support conda-pypi channel ([#2435](https://github.com/conda/rattler/pull/2435))

## [0.1.10](https://github.com/conda/rattler/compare/rattler-bin-v0.1.9...rattler-bin-v0.1.10) - 2026-05-13

### Other

- bump Rust edition to 2024 ([#2429](https://github.com/conda/rattler/pull/2429))
- remove reqwest 0.12 ([#2427](https://github.com/conda/rattler/pull/2427))
- upgrade reqwest to 0.13 and bump related crates ([#2419](https://github.com/conda/rattler/pull/2419))
- preserve Arc when crossing the Python custom-source boundary ([#2400](https://github.com/conda/rattler/pull/2400))

## [0.1.9](https://github.com/conda/rattler/compare/rattler-bin-v0.1.8...rattler-bin-v0.1.9) - 2026-05-07

### Added

- add oauth default login ([#2402](https://github.com/conda/rattler/pull/2402))

## [0.1.8](https://github.com/conda/rattler/compare/rattler-bin-v0.1.7...rattler-bin-v0.1.8) - 2026-05-04

### Other

- updated the following local packages: rattler_repodata_gateway

## [0.1.7](https://github.com/conda/rattler/compare/rattler-bin-v0.1.6...rattler-bin-v0.1.7) - 2026-05-01

### Other

- update Cargo.lock dependencies

## [0.1.6](https://github.com/conda/rattler/compare/rattler-bin-v0.1.5...rattler-bin-v0.1.6) - 2026-04-30

### Added

- implement simplified variant selection with `flags` ([#2381](https://github.com/conda/rattler/pull/2381))

### Other

- Added a getting started explainer to README ([#2334](https://github.com/conda/rattler/pull/2334))

## [0.1.5](https://github.com/conda/rattler/compare/rattler-bin-v0.1.4...rattler-bin-v0.1.5) - 2026-04-13

### Fixed

- CLI crash on malformed virtual package version ([#2327](https://github.com/conda/rattler/pull/2327))

## [0.1.4](https://github.com/conda/rattler/compare/rattler-bin-v0.1.3...rattler-bin-v0.1.4) - 2026-04-08

### Other

- updated the following local packages: rattler_conda_types, rattler_shell, rattler_upload, rattler_networking, rattler_package_streaming, rattler_cache, rattler_menuinst, rattler, rattler_solve, rattler_repodata_gateway, rattler_virtual_packages

## [0.1.3](https://github.com/conda/rattler/compare/rattler-bin-v0.1.2...rattler-bin-v0.1.3) - 2026-04-07

### Added

- Add CLI run command ([#2263](https://github.com/conda/rattler/pull/2263))
- Implement `rattler list` subcommand (and smaller `PrefixData` improvements) ([#2266](https://github.com/conda/rattler/pull/2266))
- *(bin)* Add `rattler completion` command ([#2293](https://github.com/conda/rattler/pull/2293))

## [0.1.2](https://github.com/conda/rattler/compare/rattler-bin-v0.1.1...rattler-bin-v0.1.2) - 2026-03-27

### Added

- *(solve)* Move min_age into exclude_newer, add per-channel configuration ([#2279](https://github.com/conda/rattler/pull/2279))
- Add `rattler shell-hook` ([#2290](https://github.com/conda/rattler/pull/2290))
- Add `rattler download` command, improve `rattler --help` ([#2272](https://github.com/conda/rattler/pull/2272))

## [0.1.1](https://github.com/conda/rattler/compare/rattler-bin-v0.1.0...rattler-bin-v0.1.1) - 2026-03-25

### Other

- *(rattler-bin)* release v0.1.0 ([#2270](https://github.com/conda/rattler/pull/2270))

## [0.1.0](https://github.com/conda/rattler/releases/tag/rattler-bin-v0.1.0) - 2026-03-21

### Added

- `rattler create` doc improvements and `conda create` alignment ([#2264](https://github.com/conda/rattler/pull/2264))
- Add support for downloading info files via range requests ([#1935](https://github.com/conda/rattler/pull/1935))
- support glob and regex patterns in repodata queries ([#2036](https://github.com/conda/rattler/pull/2036))
- Add CACHEDIR.TAG to environments and global cache ([#2011](https://github.com/conda/rattler/pull/2011))
- add `rattler extract` utility to the rattler-bin crate ([#1832](https://github.com/conda/rattler/pull/1832))
- implement `--exclude-newer` flag for `rattler create` command ([#1815](https://github.com/conda/rattler/pull/1815))
- derive default credentials from aws sdk ([#1629](https://github.com/conda/rattler/pull/1629))
- ability to ignore packages in the installer ([#1612](https://github.com/conda/rattler/pull/1612))
- populate `requested_spec` ([#1596](https://github.com/conda/rattler/pull/1596))
- implement extras with conditional dependencies ([#1542](https://github.com/conda/rattler/pull/1542))
- make rattler_networking system integration optional ([#1381](https://github.com/conda/rattler/pull/1381))
- add reinstallation method to installer and transaction ([#1128](https://github.com/conda/rattler/pull/1128))
- add `rattler_menuinst` crate ([#840](https://github.com/conda/rattler/pull/840))
- implement `--no-deps` and `--only-deps` ([#1068](https://github.com/conda/rattler/pull/1068))
- add S3 support ([#1008](https://github.com/conda/rattler/pull/1008))
- Add support for optional dependencies ([#1019](https://github.com/conda/rattler/pull/1019))
- speed up `PrefixRecord` loading ([#984](https://github.com/conda/rattler/pull/984))
- improve performance when linking files using `rayon` ([#985](https://github.com/conda/rattler/pull/985))
- merge pixi-build branch ([#950](https://github.com/conda/rattler/pull/950))
- start adding interface to override ([#834](https://github.com/conda/rattler/pull/834))
- add direct url repodata building ([#725](https://github.com/conda/rattler/pull/725))
- add solve strategies ([#660](https://github.com/conda/rattler/pull/660))
- exclude repodata records based on timestamp ([#654](https://github.com/conda/rattler/pull/654))
- high level repodata access ([#560](https://github.com/conda/rattler/pull/560))
- add channel priority to solve task and expose to python solve ([#598](https://github.com/conda/rattler/pull/598))
- make root dir configurable in channel config ([#602](https://github.com/conda/rattler/pull/602))
- proper archspec detection using archspec-rs ([#584](https://github.com/conda/rattler/pull/584))
- [**breaking**] optional strict parsing of matchspec and versionspec ([#552](https://github.com/conda/rattler/pull/552))
- use resolvo 0.4.0 ([#523](https://github.com/conda/rattler/pull/523))
- add timeout parameter and SolverOptions to return early ([#499](https://github.com/conda/rattler/pull/499))
- implement separate auth stores and allow using only disk auth ([#435](https://github.com/conda/rattler/pull/435))
- add channel priority and channel-specific selectors to solver info ([#394](https://github.com/conda/rattler/pull/394))
- add strict channel priority option ([#385](https://github.com/conda/rattler/pull/385))
- also fix bench
- use PackageName everywhere
- normalize package names where applicable
- add rattler_networking and AuthenticatedClient to perform authenticated requests ([#191](https://github.com/conda/rattler/pull/191))
- prepare for release ([#119](https://github.com/conda/rattler/pull/119))
- better readme ([#118](https://github.com/conda/rattler/pull/118))
- replace zulip with discord ([#116](https://github.com/conda/rattler/pull/116))
- extra methods to query spare repodata ([#110](https://github.com/conda/rattler/pull/110))
- allow caching repodata.json as .solv file ([#85](https://github.com/conda/rattler/pull/85))
- implement sparse repodata loading ([#89](https://github.com/conda/rattler/pull/89))
- create command ([#72](https://github.com/conda/rattler/pull/72))
- stateless solver ([#75](https://github.com/conda/rattler/pull/75))
- support installed (virtual) packages in libsolv ([#51](https://github.com/conda/rattler/pull/51))
- download and cache repodata.json ([#55](https://github.com/conda/rattler/pull/55))
- move all conda types to separate crate
- data models for extracting channel information ([#14](https://github.com/conda/rattler/pull/14))

### Fixed

- set AWS_LC_SYS_CMAKE_BUILDER in pixi-build package configs ([#2241](https://github.com/conda/rattler/pull/2241))
- *(networking)* cache GCS OAuth2 token across requests ([#2114](https://github.com/conda/rattler/pull/2114))
- reuse reqwest client in OCI middleware ([#2089](https://github.com/conda/rattler/pull/2089))
- more reproducible builds with pixi install and source date epoch ([#1956](https://github.com/conda/rattler/pull/1956))
- rename solver argument from lib-solv to libsolv ([#1833](https://github.com/conda/rattler/pull/1833))
- fix login authentication ([#1600](https://github.com/conda/rattler/pull/1600))
- *(ci)* run pre-commit-run for all files ([#1481](https://github.com/conda/rattler/pull/1481))
- consistent usage of rustls-tls / native-tls feature ([#1324](https://github.com/conda/rattler/pull/1324))
- added missing hyphen to relative url linking to what-is-conda section in README.md ([#1192](https://github.com/conda/rattler/pull/1192))
- use new PackageRecord when issuing reinstallation in `Transaction::from_current_and_desired` ([#1070](https://github.com/conda/rattler/pull/1070))
- fix-up shebangs with spaces ([#887](https://github.com/conda/rattler/pull/887))
- typos ([#849](https://github.com/conda/rattler/pull/849))
- allow `gcs://` and `oci://` in gateway ([#845](https://github.com/conda/rattler/pull/845))
- move more links to the conda org from conda-incubator ([#816](https://github.com/conda/rattler/pull/816))
- use conda-incubator
- use the output of `readlink` as hash for softlinks ([#643](https://github.com/conda/rattler/pull/643))
- better value for `link` field ([#610](https://github.com/conda/rattler/pull/610))
- no shebang on windows to make spaces in prefix work ([#611](https://github.com/conda/rattler/pull/611))
- run post-link scripts ([#574](https://github.com/conda/rattler/pull/574))
- dont use workspace dependencies for local crates ([#546](https://github.com/conda/rattler/pull/546))
- initial releaze-pls config
- remove drop-bomb, move empty folder removal to `post_process` ([#519](https://github.com/conda/rattler/pull/519))
- consistent clobbering & removal of `__pycache__` ([#437](https://github.com/conda/rattler/pull/437))
- add python docs badge
- make FetchRepoDataOptions cloneable ([#321](https://github.com/conda/rattler/pull/321))
- add retry behavior for package cache downloads ([#280](https://github.com/conda/rattler/pull/280))
- clippy warnings
- allow downloading of repodata.json to fail for arch specific channels ([#174](https://github.com/conda/rattler/pull/174))
- typo libsolve -> libsolv ([#164](https://github.com/conda/rattler/pull/164))
- change urls from baszalmstra to mamba-org
- build badge
- tests and clippy
- remove dependencies required for the library ([#15](https://github.com/conda/rattler/pull/15))

### Other

- Publish rattler-bin ([#2269](https://github.com/conda/rattler/pull/2269))
- Improve range request API, fix 416 issue ([#2199](https://github.com/conda/rattler/pull/2199))
- Typo and clippy fixes ([#2047](https://github.com/conda/rattler/pull/2047))
- Improve AuthenticationStorage ([#1026](https://github.com/conda/rattler/pull/1026))
- enable using sharded repodata for custom channels ([#910](https://github.com/conda/rattler/pull/910))
- update all versions of packages ([#886](https://github.com/conda/rattler/pull/886))
- make virtual package overrides none by default consistently ([#842](https://github.com/conda/rattler/pull/842))
