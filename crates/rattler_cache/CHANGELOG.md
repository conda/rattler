# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.14.0](https://github.com/conda/rattler/compare/rattler_cache-v0.13.0...rattler_cache-v0.14.0) - 2027-01-01

### Fixed

- *(rattler_cache)* replace fs4 with standard library file locking ([#3462](https://github.com/conda/rattler/pull/3462))
- *(conda-types)* [**breaking**] harden paths in paths.json and enforce normalization ([#3400](https://github.com/conda/rattler/pull/3400))

## [0.13.0](https://github.com/conda/rattler/compare/rattler_cache-v0.12.10...rattler_cache-v0.13.0) - 2026-12-17

### Added

- *(conda_version)* [**breaking**] add strict and lenient parse modes to versions ([#3399](https://github.com/conda/rattler/pull/3399))

### Fixed

- *(cache)* always treat the default package cache as writable ([#3401](https://github.com/conda/rattler/pull/3401))

## [0.12.10](https://github.com/conda/rattler/compare/rattler_cache-v0.12.9...rattler_cache-v0.12.10) - 2026-12-16

### Other

- updated the following local packages: rattler_conda_types, rattler_config, rattler_package_streaming, rattler_networking

## [0.12.9](https://github.com/conda/rattler/compare/rattler_cache-v0.12.8...rattler_cache-v0.12.9) - 2026-12-14

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming, rattler_config

## [0.12.8](https://github.com/conda/rattler/compare/rattler_cache-v0.12.7...rattler_cache-v0.12.8) - 2026-12-10

### Added

- *(config)* configure package cache layers ([#3219](https://github.com/conda/rattler/pull/3219))

## [0.12.7](https://github.com/conda/rattler/compare/rattler_cache-v0.12.6...rattler_cache-v0.12.7) - 2026-12-10

### Fixed

- Ignore an empty RATTLER_CACHE_DIR ([#3326](https://github.com/conda/rattler/pull/3326))
- only retry transient I/O errors in should_retry() ([#2317](https://github.com/conda/rattler/pull/2317))
- respect umask for persisted prefix records and caches ([#3205](https://github.com/conda/rattler/pull/3205))

## [0.12.6](https://github.com/conda/rattler/compare/rattler_cache-v0.12.5...rattler_cache-v0.12.6) - 2026-12-03

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_networking

## [0.12.5](https://github.com/conda/rattler/compare/rattler_cache-v0.12.4...rattler_cache-v0.12.5) - 2026-12-02

### Fixed

- *(cache)* start every download retry from an empty directory ([#3232](https://github.com/conda/rattler/pull/3232))

### Other

- *(ci)* Update dependency rust-src to ~=1.100.0 ([#3259](https://github.com/conda/rattler/pull/3259))
- remove unused dependencies ([#3217](https://github.com/conda/rattler/pull/3217))

## [0.12.4](https://github.com/conda/rattler/compare/rattler_cache-v0.12.3...rattler_cache-v0.12.4) - 2026-11-12

### Other

- *(exec)* faster `--dematerialized` environments with a writable overlay ([#3139](https://github.com/conda/rattler/pull/3139))

## [0.12.3](https://github.com/conda/rattler/compare/rattler_cache-v0.12.2...rattler_cache-v0.12.3) - 2026-11-06

### Other

- update Cargo.toml dependencies

## [0.12.2](https://github.com/conda/rattler/compare/rattler_cache-v0.12.1...rattler_cache-v0.12.2) - 2026-11-04

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.12.1](https://github.com/conda/rattler/compare/rattler_cache-v0.12.0...rattler_cache-v0.12.1) - 2026-11-02

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming

## [0.12.0](https://github.com/conda/rattler/compare/rattler_cache-v0.11.1...rattler_cache-v0.12.0) - 2026-10-30

### Fixed

- *(cache)* [**breaking**] record the sha256 of fetched packages and don't reuse unhashed entries ([#2959](https://github.com/conda/rattler/pull/2959))

## [0.11.1](https://github.com/conda/rattler/compare/rattler_cache-v0.11.0...rattler_cache-v0.11.1) - 2026-10-30

### Other

- updated the following local packages: rattler_package_streaming

## [0.11.0](https://github.com/conda/rattler/compare/rattler_cache-v0.10.21...rattler_cache-v0.11.0) - 2026-10-28

### Added

- *(cache)* download and cache wheels as extracted conda packages ([#2964](https://github.com/conda/rattler/pull/2964))

## [0.10.21](https://github.com/conda/rattler/compare/rattler_cache-v0.10.20...rattler_cache-v0.10.21) - 2026-10-27

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.10.20](https://github.com/conda/rattler/compare/rattler_cache-v0.10.19...rattler_cache-v0.10.20) - 2026-10-16

### Added

- *(py-rattler)* expose PackageCache in py-rattler ([#632](https://github.com/conda/rattler/pull/632)) ([#2915](https://github.com/conda/rattler/pull/2915))

## [0.10.19](https://github.com/conda/rattler/compare/rattler_cache-v0.10.18...rattler_cache-v0.10.19) - 2026-10-13

### Added

- *(cache)* expose package cache layer configuration ([#2933](https://github.com/conda/rattler/pull/2933))

### Other

- Add `BuildString` to rattler_conda_types ([#2430](https://github.com/conda/rattler/pull/2430))

## [0.10.18](https://github.com/conda/rattler/compare/rattler_cache-v0.10.17...rattler_cache-v0.10.18) - 2026-10-09

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming

## [0.10.17](https://github.com/conda/rattler/compare/rattler_cache-v0.10.16...rattler_cache-v0.10.17) - 2026-10-07

### Other

- bump rust to 1.98.1 ([#2906](https://github.com/conda/rattler/pull/2906))

## [0.10.16](https://github.com/conda/rattler/compare/rattler_cache-v0.10.15...rattler_cache-v0.10.16) - 2026-10-06

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming

## [0.10.15](https://github.com/conda/rattler/compare/rattler_cache-v0.10.14...rattler_cache-v0.10.15) - 2026-10-05

### Added

- add rattler_virtual_package_detectors ([#2863](https://github.com/conda/rattler/pull/2863))

## [0.10.14](https://github.com/conda/rattler/compare/rattler_cache-v0.10.13...rattler_cache-v0.10.14) - 2026-10-05

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.10.13](https://github.com/conda/rattler/compare/rattler_cache-v0.10.12...rattler_cache-v0.10.13) - 2026-09-29

### Other

- updated the following local packages: rattler_digest, rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.10.12](https://github.com/conda/rattler/compare/rattler_cache-v0.10.11...rattler_cache-v0.10.12) - 2026-09-23

### Added

- add standalone Sigstore attestation verification ([#2794](https://github.com/conda/rattler/pull/2794))

## [0.10.11](https://github.com/conda/rattler/compare/rattler_cache-v0.10.10...rattler_cache-v0.10.11) - 2026-09-17

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.10.10](https://github.com/conda/rattler/compare/rattler_cache-v0.10.9...rattler_cache-v0.10.10) - 2026-09-04

### Other

- updated the following local packages: rattler_package_streaming

## [0.10.9](https://github.com/conda/rattler/compare/rattler_cache-v0.10.8...rattler_cache-v0.10.9) - 2026-08-27

### Other

- updated the following local packages: rattler_redaction, rattler_package_streaming, rattler_conda_types, rattler_networking

## [0.10.8](https://github.com/conda/rattler/compare/rattler_cache-v0.10.7...rattler_cache-v0.10.8) - 2026-08-26

### Other

- updated the following local packages: rattler_redaction, rattler_conda_types, rattler_package_streaming, rattler_networking

## [0.10.7](https://github.com/conda/rattler/compare/rattler_cache-v0.10.6...rattler_cache-v0.10.7) - 2026-08-21

### Other

- updated the following local packages: rattler_redaction, rattler_conda_types, rattler_package_streaming, rattler_networking

## [0.10.6](https://github.com/conda/rattler/compare/rattler_cache-v0.10.5...rattler_cache-v0.10.6) - 2026-08-15

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.10.5](https://github.com/conda/rattler/compare/rattler_cache-v0.10.4...rattler_cache-v0.10.5) - 2026-08-11

### Added

- *(rattler_cache)* add package layer filtering ([#2652](https://github.com/conda/rattler/pull/2652))

## [0.10.4](https://github.com/conda/rattler/compare/rattler_cache-v0.10.3...rattler_cache-v0.10.4) - 2026-07-24

### Added

- let callers restrict which candidates a solve may pick ([#2609](https://github.com/conda/rattler/pull/2609))

### Fixed

- *(rattler_cache)* detect read-only filesystems in PackageCacheLayer ([#2594](https://github.com/conda/rattler/pull/2594))

## [0.10.3](https://github.com/conda/rattler/compare/rattler_cache-v0.10.2...rattler_cache-v0.10.3) - 2026-07-14

### Other

- update dependencies ([#2589](https://github.com/conda/rattler/pull/2589))

## [0.10.2](https://github.com/conda/rattler/compare/rattler_cache-v0.10.1...rattler_cache-v0.10.2) - 2026-07-09

### Fixed

- make the Windows package-cache rename retry actually fire ([#2555](https://github.com/conda/rattler/pull/2555))

## [0.10.1](https://github.com/conda/rattler/compare/rattler_cache-v0.10.0...rattler_cache-v0.10.1) - 2026-06-26

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming

## [0.10.0](https://github.com/conda/rattler/compare/rattler_cache-v0.9.2...rattler_cache-v0.10.0) - 2026-06-17

### Added

- use semaphore for concurrent downloads ([#2475](https://github.com/conda/rattler/pull/2475))

### Fixed

- include sha256 in cache key for file:// packages ([#2507](https://github.com/conda/rattler/pull/2507))

## [0.9.2](https://github.com/conda/rattler/compare/rattler_cache-v0.9.1...rattler_cache-v0.9.2) - 2026-06-09

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_networking

## [0.9.1](https://github.com/conda/rattler/compare/rattler_cache-v0.9.0...rattler_cache-v0.9.1) - 2026-06-04

### Added

- rattler exec implementation ([#2463](https://github.com/conda/rattler/pull/2463))

## [0.9.0](https://github.com/conda/rattler/compare/rattler_cache-v0.8.2...rattler_cache-v0.9.0) - 2026-06-02

### Fixed

- *(test)* fix `rattler_cache::package_cache::test_flaky` ([#2471](https://github.com/conda/rattler/pull/2471))
- retry temp-directory rename on transient Windows errors ([#2453](https://github.com/conda/rattler/pull/2453))

### Other

- Merge commit from fork
- update some crates (sigstore, md5, sha2, ...) ([#2444](https://github.com/conda/rattler/pull/2444))

## [0.8.2](https://github.com/conda/rattler/compare/rattler_cache-v0.8.1...rattler_cache-v0.8.2) - 2026-05-19

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.8.1](https://github.com/conda/rattler/compare/rattler_cache-v0.8.0...rattler_cache-v0.8.1) - 2026-05-19

### Added

- channel index options (TOML) for `rattler-index` ([#2390](https://github.com/conda/rattler/pull/2390))

## [0.8.0](https://github.com/conda/rattler/compare/rattler_cache-v0.7.1...rattler_cache-v0.8.0) - 2026-05-13

### Other

- bump Rust edition to 2024 ([#2429](https://github.com/conda/rattler/pull/2429))
- remove reqwest 0.12 ([#2427](https://github.com/conda/rattler/pull/2427))
- upgrade reqwest to 0.13 and bump related crates ([#2419](https://github.com/conda/rattler/pull/2419))

## [0.7.1](https://github.com/conda/rattler/compare/rattler_cache-v0.7.0...rattler_cache-v0.7.1) - 2026-05-07

### Other

- update Cargo.toml dependencies

## [0.7.0](https://github.com/conda/rattler/compare/rattler_cache-v0.6.22...rattler_cache-v0.7.0) - 2026-05-01

### Added

- [**breaking**] lockfile v7 ([#2348](https://github.com/conda/rattler/pull/2348))

## [0.6.22](https://github.com/conda/rattler/compare/rattler_cache-v0.6.21...rattler_cache-v0.6.22) - 2026-04-30

### Other

- Added a getting started explainer to README ([#2334](https://github.com/conda/rattler/pull/2334))

## [0.6.21](https://github.com/conda/rattler/compare/rattler_cache-v0.6.20...rattler_cache-v0.6.21) - 2026-04-13

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.20](https://github.com/conda/rattler/compare/rattler_cache-v0.6.19...rattler_cache-v0.6.20) - 2026-04-08

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.19](https://github.com/conda/rattler/compare/rattler_cache-v0.6.18...rattler_cache-v0.6.19) - 2026-04-07

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.18](https://github.com/conda/rattler/compare/rattler_cache-v0.6.17...rattler_cache-v0.6.18) - 2026-03-25

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.17](https://github.com/conda/rattler/compare/rattler_cache-v0.6.16...rattler_cache-v0.6.17) - 2026-03-20

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.16](https://github.com/conda/rattler/compare/rattler_cache-v0.6.15...rattler_cache-v0.6.16) - 2026-03-18

### Other

- update Cargo.toml dependencies

## [0.6.15](https://github.com/conda/rattler/compare/rattler_cache-v0.6.14...rattler_cache-v0.6.15) - 2026-03-16

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.14](https://github.com/conda/rattler/compare/rattler_cache-v0.6.13...rattler_cache-v0.6.14) - 2026-02-25

### Fixed

- *(rattler)* handle cleanup failures without panicking ([#2088](https://github.com/conda/rattler/pull/2088))

## [0.6.13](https://github.com/conda/rattler/compare/rattler_cache-v0.6.12...rattler_cache-v0.6.13) - 2026-02-20

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.12](https://github.com/conda/rattler/compare/rattler_cache-v0.6.11...rattler_cache-v0.6.12) - 2026-02-19

### Fixed

- retry at least three times during install ([#2068](https://github.com/conda/rattler/pull/2068))

### Other

- Typo and clippy fixes ([#2047](https://github.com/conda/rattler/pull/2047))

## [0.6.11](https://github.com/conda/rattler/compare/rattler_cache-v0.6.10...rattler_cache-v0.6.11) - 2026-02-10

### Other

- updated the following local packages: rattler_package_streaming

## [0.6.10](https://github.com/conda/rattler/compare/rattler_cache-v0.6.9...rattler_cache-v0.6.10) - 2026-02-04

### Added

- Add CACHEDIR.TAG to environments and global cache ([#2011](https://github.com/conda/rattler/pull/2011))

## [0.6.9](https://github.com/conda/rattler/compare/rattler_cache-v0.6.8...rattler_cache-v0.6.9) - 2026-01-22

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.8](https://github.com/baszalmstra/rattler/compare/rattler_cache-v0.6.7...rattler_cache-v0.6.8) - 2026-01-22

### Fixed

- changelog

## [0.6.7](https://github.com/conda/rattler/compare/rattler_cache-v0.6.6...rattler_cache-v0.6.7) - 2026-01-22

### Added

- add support for `packages.whl` and wheel archives types ([#1988](https://github.com/conda/rattler/pull/1988))
- allow skipping validation completely and add atomic extraction ([#1972](https://github.com/conda/rattler/pull/1972))

### Other

- add type for archive file name ([#1999](https://github.com/conda/rattler/pull/1999))

## [0.6.6](https://github.com/conda/rattler/compare/rattler_cache-v0.6.5...rattler_cache-v0.6.6) - 2025-12-18

### Other

- update README.md with new banner image ([#1926](https://github.com/conda/rattler/pull/1926))

## [0.6.5](https://github.com/conda/rattler/compare/rattler_cache-v0.6.4...rattler_cache-v0.6.5) - 2025-12-08

### Other

- update Cargo.toml dependencies

## [0.6.4](https://github.com/conda/rattler/compare/rattler_cache-v0.6.3...rattler_cache-v0.6.4) - 2025-11-27

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.3](https://github.com/conda/rattler/compare/rattler_cache-v0.6.2...rattler_cache-v0.6.3) - 2025-11-25

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.2](https://github.com/conda/rattler/compare/rattler_cache-v0.6.1...rattler_cache-v0.6.2) - 2025-11-22

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_networking

## [0.6.1](https://github.com/conda/rattler/compare/rattler_cache-v0.6.0...rattler_cache-v0.6.1) - 2025-11-20

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.6.0](https://github.com/conda/rattler/compare/rattler_cache-v0.5.0...rattler_cache-v0.6.0) - 2025-11-19

### Added

- cache and reuse `paths.json` and `index.json` from package validation ([#1837](https://github.com/conda/rattler/pull/1837))

## [0.5.0](https://github.com/conda/rattler/compare/rattler_cache-v0.4.1...rattler_cache-v0.5.0) - 2025-11-13

### Added

- add validation mode argument to PackageCache layers ([#1834](https://github.com/conda/rattler/pull/1834))

### Other

- remove cache lock mutex ([#1809](https://github.com/conda/rattler/pull/1809))
- use global cache lock to reduce per-package lock overhead ([#1818](https://github.com/conda/rattler/pull/1818))

## [0.4.1](https://github.com/conda/rattler/compare/rattler_cache-v0.4.0...rattler_cache-v0.4.1) - 2025-10-28

### Other

- Replace fxhash with ahash ([#1674](https://github.com/conda/rattler/pull/1674))

## [0.4.0](https://github.com/conda/rattler/compare/rattler_cache-v0.3.41...rattler_cache-v0.4.0) - 2025-10-25

### Added

- add support for layered package cache ([#1003](https://github.com/conda/rattler/pull/1003))

## [0.3.41](https://github.com/conda/rattler/compare/rattler_cache-v0.3.40...rattler_cache-v0.3.41) - 2025-10-18

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming, rattler_networking

## [0.3.40](https://github.com/conda/rattler/compare/rattler_cache-v0.3.39...rattler_cache-v0.3.40) - 2025-10-17

### Other

- updated the following local packages: rattler_digest, rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.39](https://github.com/conda/rattler/compare/rattler_cache-v0.3.38...rattler_cache-v0.3.39) - 2025-10-14

### Other

- updated the following local packages: rattler_digest, rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.38](https://github.com/conda/rattler/compare/rattler_cache-v0.3.37...rattler_cache-v0.3.38) - 2025-10-13

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming

## [0.3.37](https://github.com/conda/rattler/compare/rattler_cache-v0.3.36...rattler_cache-v0.3.37) - 2025-10-07

### Fixed

- ignore md5 hash if sha256 already matches ([#1703](https://github.com/conda/rattler/pull/1703))

## [0.3.36](https://github.com/conda/rattler/compare/rattler_cache-v0.3.35...rattler_cache-v0.3.36) - 2025-10-03

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.35](https://github.com/conda/rattler/compare/rattler_cache-v0.3.34...rattler_cache-v0.3.35) - 2025-09-30

### Other

- add LazyClient to late initialize the reqwest client ([#1687](https://github.com/conda/rattler/pull/1687))

## [0.3.34](https://github.com/conda/rattler/compare/rattler_cache-v0.3.33...rattler_cache-v0.3.34) - 2025-09-05

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.33](https://github.com/conda/rattler/compare/rattler_cache-v0.3.32...rattler_cache-v0.3.33) - 2025-09-04

### Other

- updated the following local packages: rattler_networking, rattler_package_streaming

## [0.3.32](https://github.com/conda/rattler/compare/rattler_cache-v0.3.31...rattler_cache-v0.3.32) - 2025-09-02

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.31](https://github.com/conda/rattler/compare/rattler_cache-v0.3.30...rattler_cache-v0.3.31) - 2025-08-15

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.30](https://github.com/conda/rattler/compare/rattler_cache-v0.3.29...rattler_cache-v0.3.30) - 2025-08-12

### Added

- Redact token in url when reporting a HashMismatch error ([#1579](https://github.com/conda/rattler/pull/1579))
- Provide more details when hash mismatch occurs ([#1577](https://github.com/conda/rattler/pull/1577))

### Fixed

- improve hash mismatch warning to include package path ([#1573](https://github.com/conda/rattler/pull/1573))

## [0.3.29](https://github.com/conda/rattler/compare/rattler_cache-v0.3.28...rattler_cache-v0.3.29) - 2025-07-28

### Other

- updated the following local packages: rattler_package_streaming

## [0.3.28](https://github.com/conda/rattler/compare/rattler_cache-v0.3.27...rattler_cache-v0.3.28) - 2025-07-23

### Other

- update Cargo.toml dependencies

## [0.3.27](https://github.com/conda/rattler/compare/rattler_cache-v0.3.26...rattler_cache-v0.3.27) - 2025-07-21

### Other

- updated the following local packages: rattler_digest, rattler_conda_types, rattler_package_streaming, rattler_networking

## [0.3.26](https://github.com/conda/rattler/compare/rattler_cache-v0.3.25...rattler_cache-v0.3.26) - 2025-07-14

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.25](https://github.com/conda/rattler/compare/rattler_cache-v0.3.24...rattler_cache-v0.3.25) - 2025-07-09

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.24](https://github.com/conda/rattler/compare/rattler_cache-v0.3.23...rattler_cache-v0.3.24) - 2025-07-01

### Fixed

- *(ci)* run pre-commit-run for all files ([#1481](https://github.com/conda/rattler/pull/1481))

## [0.3.23](https://github.com/conda/rattler/compare/rattler_cache-v0.3.22...rattler_cache-v0.3.23) - 2025-06-26

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.22](https://github.com/conda/rattler/compare/rattler_cache-v0.3.21...rattler_cache-v0.3.22) - 2025-06-25

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.21](https://github.com/conda/rattler/compare/rattler_cache-v0.3.20...rattler_cache-v0.3.21) - 2025-06-23

### Other

- update npm name ([#1368](https://github.com/conda/rattler/pull/1368))
- update readme ([#1364](https://github.com/conda/rattler/pull/1364))

## [0.3.20](https://github.com/conda/rattler/compare/rattler_cache-v0.3.19...rattler_cache-v0.3.20) - 2025-05-23

### Fixed

- consistent usage of rustls-tls / native-tls feature ([#1324](https://github.com/conda/rattler/pull/1324))

## [0.3.19](https://github.com/conda/rattler/compare/rattler_cache-v0.3.18...rattler_cache-v0.3.19) - 2025-05-16

### Other

- make sure that md5 also works as `CacheKey` ([#1293](https://github.com/conda/rattler/pull/1293))
- Bump zip to 3.0.0 ([#1310](https://github.com/conda/rattler/pull/1310))

## [0.3.18](https://github.com/conda/rattler/compare/rattler_cache-v0.3.17...rattler_cache-v0.3.18) - 2025-05-03

### Other

- lock workspace member dependencies ([#1279](https://github.com/conda/rattler/pull/1279))

## [0.3.17](https://github.com/conda/rattler/compare/rattler_cache-v0.3.16...rattler_cache-v0.3.17) - 2025-04-10

### Fixed

- Add location to the cache key ([#1143](https://github.com/conda/rattler/pull/1143))

## [0.3.16](https://github.com/conda/rattler/compare/rattler_cache-v0.3.15...rattler_cache-v0.3.16) - 2025-04-04

### Other

- update Cargo.toml dependencies

## [0.3.15](https://github.com/conda/rattler/compare/rattler_cache-v0.3.14...rattler_cache-v0.3.15) - 2025-03-14

### Other

- updated the following local packages: rattler_conda_types, rattler_networking

## [0.3.14](https://github.com/conda/rattler/compare/rattler_cache-v0.3.13...rattler_cache-v0.3.14) - 2025-03-10

### Other

- update Cargo.toml dependencies

## [0.3.13](https://github.com/conda/rattler/compare/rattler_cache-v0.3.12...rattler_cache-v0.3.13) - 2025-03-04

### Added

- *(js)* compile `rattler_solve` and `rattler_repodata_gateway` ([#1108](https://github.com/conda/rattler/pull/1108))

## [0.3.12](https://github.com/conda/rattler/compare/rattler_cache-v0.3.11...rattler_cache-v0.3.12) - 2025-02-28

### Other

- update Cargo.toml dependencies

## [0.3.11](https://github.com/conda/rattler/compare/rattler_cache-v0.3.10...rattler_cache-v0.3.11) - 2025-02-27

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_package_streaming

## [0.3.10](https://github.com/conda/rattler/compare/rattler_cache-v0.3.9...rattler_cache-v0.3.10) - 2025-02-25

### Added

- add run_exports cache (#1060)

### Fixed

- support file URL for run exports cache (#1081)

### Other

- use run-exports (#1077)

## [0.3.9](https://github.com/conda/rattler/compare/rattler_cache-v0.3.8...rattler_cache-v0.3.9) - 2025-02-18

### Other

- update Cargo.toml dependencies

## [0.3.8](https://github.com/conda/rattler/compare/rattler_cache-v0.3.7...rattler_cache-v0.3.8) - 2025-02-06

### Other

- bump rust 1.84.1 (#1053)

## [0.3.7](https://github.com/conda/rattler/compare/rattler_cache-v0.3.6...rattler_cache-v0.3.7) - 2025-02-06

### Other

- updated the following local packages: rattler_networking

## [0.3.6](https://github.com/conda/rattler/compare/rattler_cache-v0.3.5...rattler_cache-v0.3.6) - 2025-02-03

### Other

- updated the following local packages: rattler_conda_types, rattler_networking

## [0.3.5](https://github.com/conda/rattler/compare/rattler_cache-v0.3.4...rattler_cache-v0.3.5) - 2025-01-23

### Other

- updated the following local packages: rattler_conda_types, rattler_networking

## [0.3.4](https://github.com/conda/rattler/compare/rattler_cache-v0.3.3...rattler_cache-v0.3.4) - 2025-01-09

### Other

- updated the following local packages: rattler_conda_types

## [0.3.3](https://github.com/conda/rattler/compare/rattler_cache-v0.3.2...rattler_cache-v0.3.3) - 2025-01-09

### Other

- updated the following local packages: rattler_conda_types

## [0.3.2](https://github.com/conda/rattler/compare/rattler_cache-v0.3.1...rattler_cache-v0.3.2) - 2025-01-08

### Fixed

- retry failed repodata streaming on io error (#1017)

### Other

- update dependencies (#1009)

## [0.3.1](https://github.com/conda/rattler/compare/rattler_cache-v0.3.0...rattler_cache-v0.3.1) - 2024-12-20

### Other

- reflink directories at once on macOS (#995)

## [0.3.0](https://github.com/conda/rattler/compare/rattler_cache-v0.2.15...rattler_cache-v0.3.0) - 2024-12-17

### Added

- speed up `PrefixRecord` loading (#984)
- improve performance when linking files using `rayon` (#985)

## [0.2.15](https://github.com/conda/rattler/compare/rattler_cache-v0.2.14...rattler_cache-v0.2.15) - 2024-12-13

### Other

- updated the following local packages: rattler_conda_types

## [0.2.14](https://github.com/conda/rattler/compare/rattler_cache-v0.2.13...rattler_cache-v0.2.14) - 2024-12-12

### Fixed
- package cache lock file_name was incorrect ([#977](https://github.com/conda/rattler/pull/977))

## [0.2.13](https://github.com/conda/rattler/compare/rattler_cache-v0.2.12...rattler_cache-v0.2.13) - 2024-12-05

### Other

- updated the following local packages: rattler_networking

## [0.2.12](https://github.com/conda/rattler/compare/rattler_cache-v0.2.11...rattler_cache-v0.2.12) - 2024-11-30

### Added

- use `fs-err` also for tokio ([#958](https://github.com/conda/rattler/pull/958))

## [0.2.11](https://github.com/conda/rattler/compare/rattler_cache-v0.2.10...rattler_cache-v0.2.11) - 2024-11-18

### Other

- updated the following local packages: rattler_networking

## [0.2.10](https://github.com/conda/rattler/compare/rattler_cache-v0.2.9...rattler_cache-v0.2.10) - 2024-11-18

### Other

- updated the following local packages: rattler_conda_types

## [0.2.9](https://github.com/conda/rattler/compare/rattler_cache-v0.2.8...rattler_cache-v0.2.9) - 2024-11-14

### Added

- set cache directory ([#934](https://github.com/conda/rattler/pull/934))

## [0.2.8](https://github.com/conda/rattler/compare/rattler_cache-v0.2.7...rattler_cache-v0.2.8) - 2024-11-04

### Other

- update Cargo.toml dependencies

## [0.2.7](https://github.com/conda/rattler/compare/rattler_cache-v0.2.6...rattler_cache-v0.2.7) - 2024-10-21

### Added

- use sha in cache lock file, needed for source builds. ([#901](https://github.com/conda/rattler/pull/901))

## [0.2.6](https://github.com/conda/rattler/compare/rattler_cache-v0.2.5...rattler_cache-v0.2.6) - 2024-10-07

### Other

- updated the following local packages: rattler_conda_types, rattler_package_streaming

## [0.2.5](https://github.com/conda/rattler/compare/rattler_cache-v0.2.4...rattler_cache-v0.2.5) - 2024-10-03

### Other

- updated the following local packages: rattler_conda_types

## [0.2.4](https://github.com/conda/rattler/compare/rattler_cache-v0.2.3...rattler_cache-v0.2.4) - 2024-09-23

### Other

- updated the following local packages: rattler_conda_types

## [0.2.3](https://github.com/conda/rattler/compare/rattler_cache-v0.2.2...rattler_cache-v0.2.3) - 2024-09-09

### Other

- updated the following local packages: rattler_conda_types

## [0.2.2](https://github.com/conda/rattler/compare/rattler_cache-v0.2.1...rattler_cache-v0.2.2) - 2024-09-05

### Fixed
- typos ([#849](https://github.com/conda/rattler/pull/849))

## [0.2.1](https://github.com/conda/rattler/compare/rattler_cache-v0.2.0...rattler_cache-v0.2.1) - 2024-09-03

### Fixed
- allow `gcs://` and `oci://` in gateway ([#845](https://github.com/conda/rattler/pull/845))

## [0.2.0](https://github.com/conda/rattler/compare/rattler_cache-v0.1.9...rattler_cache-v0.2.0) - 2024-09-03

### Other
- make PackageCache multi-process safe ([#837](https://github.com/conda/rattler/pull/837))

## [0.1.9](https://github.com/conda/rattler/compare/rattler_cache-v0.1.8...rattler_cache-v0.1.9) - 2024-09-02

### Other
- updated the following local packages: rattler_conda_types, rattler_package_streaming

## [0.1.8](https://github.com/conda/rattler/compare/rattler_cache-v0.1.7...rattler_cache-v0.1.8) - 2024-08-16

### Other
- updated the following local packages: rattler_networking

## [0.1.7](https://github.com/conda/rattler/compare/rattler_cache-v0.1.6...rattler_cache-v0.1.7) - 2024-08-15

### Fixed
- move more links to the conda org from conda-incubator ([#816](https://github.com/conda/rattler/pull/816))

### Other
- change links from conda-incubator to conda ([#813](https://github.com/conda/rattler/pull/813))
- update banner ([#808](https://github.com/conda/rattler/pull/808))

## [0.1.6](https://github.com/baszalmstra/rattler/compare/rattler_cache-v0.1.5...rattler_cache-v0.1.6) - 2024-08-06

### Other
- updated the following local packages: rattler_conda_types

## [0.1.5](https://github.com/baszalmstra/rattler/compare/rattler_cache-v0.1.4...rattler_cache-v0.1.5) - 2024-08-02

### Other
- mark some crates 1.0 ([#789](https://github.com/baszalmstra/rattler/pull/789))

## [0.1.4](https://github.com/conda/rattler/compare/rattler_cache-v0.1.3...rattler_cache-v0.1.4) - 2024-07-23

### Other
- updated the following local packages: rattler_conda_types

## [0.1.3](https://github.com/conda/rattler/compare/rattler_cache-v0.1.2...rattler_cache-v0.1.3) - 2024-07-23

### Other
- updated the following local packages: rattler_conda_types

## [0.1.2](https://github.com/conda/rattler/compare/rattler_cache-v0.1.1...rattler_cache-v0.1.2) - 2024-07-15

### Other
- bump dependencies and remove unused ones ([#771](https://github.com/conda/rattler/pull/771))

## [0.1.1](https://github.com/conda/rattler/compare/rattler_cache-v0.1.0...rattler_cache-v0.1.1) - 2024-07-08

### Added
- add direct url repodata building ([#725](https://github.com/conda/rattler/pull/725))

### Fixed
- run clippy on all targets ([#762](https://github.com/conda/rattler/pull/762))

## [0.1.0](https://github.com/baszalmstra/rattler/releases/tag/rattler_cache-v0.1.0) - 2024-06-04

### Other
- remove lfs ([#512](https://github.com/baszalmstra/rattler/pull/512))
- move the cache tooling into its own crate for reuse downstream ([#721](https://github.com/baszalmstra/rattler/pull/721))
