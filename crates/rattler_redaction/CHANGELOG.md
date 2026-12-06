# Changelog
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.8](https://github.com/conda/rattler/compare/rattler_redaction-v0.2.7...rattler_redaction-v0.2.8) - 2026-12-02

### Fixed

- *(sigstore)* strip URL from sidecar fetch error sources ([#3255](https://github.com/conda/rattler/pull/3255))
- never render credentials in match specs ([#3239](https://github.com/conda/rattler/pull/3239))

### Other

- *(ci)* Update dependency rust-src to ~=1.100.0 ([#3259](https://github.com/conda/rattler/pull/3259))

## [0.2.7](https://github.com/conda/rattler/compare/rattler_redaction-v0.2.6...rattler_redaction-v0.2.7) - 2026-10-05

### Added

- add rattler_virtual_package_detectors ([#2863](https://github.com/conda/rattler/pull/2863))

## [0.2.6](https://github.com/conda/rattler/compare/rattler_redaction-v0.2.5...rattler_redaction-v0.2.6) - 2026-09-23

### Added

- add standalone Sigstore attestation verification ([#2794](https://github.com/conda/rattler/pull/2794))

## [0.2.5](https://github.com/conda/rattler/compare/rattler_redaction-v0.2.4...rattler_redaction-v0.2.5) - 2026-08-27

### Added

- mask SAS signatures in rattler_redaction ([#2729](https://github.com/conda/rattler/pull/2729))

## [0.2.4](https://github.com/conda/rattler/compare/rattler_redaction-v0.2.3...rattler_redaction-v0.2.4) - 2026-08-26

### Other

- rename CEP 146 to CEP 48 ([#2717](https://github.com/conda/rattler/pull/2717))

## [0.2.3](https://github.com/conda/rattler/compare/rattler_redaction-v0.2.2...rattler_redaction-v0.2.3) - 2026-08-21

### Fixed

- recover merged CEP 48 PRs (#2674, #2673, #2670)

## [0.2.2](https://github.com/conda/rattler/compare/rattler_redaction-v0.2.1...rattler_redaction-v0.2.2) - 2026-07-14

### Other

- update Cargo.toml dependencies

## [0.2.1](https://github.com/conda/rattler/compare/rattler_redaction-v0.2.0...rattler_redaction-v0.2.1) - 2026-05-19

### Added

- channel index options (TOML) for `rattler-index` ([#2390](https://github.com/conda/rattler/pull/2390))

## [0.2.0](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.15...rattler_redaction-v0.2.0) - 2026-05-13

### Other

- remove reqwest 0.12 ([#2427](https://github.com/conda/rattler/pull/2427))
- upgrade reqwest to 0.13 and bump related crates ([#2419](https://github.com/conda/rattler/pull/2419))

## [0.1.15](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.14...rattler_redaction-v0.1.15) - 2026-05-07

### Other

- update Cargo.toml dependencies

## [0.1.14](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.13...rattler_redaction-v0.1.14) - 2026-04-30

### Other

- Added a getting started explainer to README ([#2334](https://github.com/conda/rattler/pull/2334))

## [0.1.13](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.12...rattler_redaction-v0.1.13) - 2025-12-18

### Other

- update README.md with new banner image ([#1926](https://github.com/conda/rattler/pull/1926))

## [0.1.12](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.11...rattler_redaction-v0.1.12) - 2025-07-01

### Fixed

- *(ci)* run pre-commit-run for all files ([#1481](https://github.com/conda/rattler/pull/1481))

## [0.1.11](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.10...rattler_redaction-v0.1.11) - 2025-06-23

### Other

- update npm name ([#1368](https://github.com/conda/rattler/pull/1368))
- update readme ([#1364](https://github.com/conda/rattler/pull/1364))

## [0.1.10](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.9...rattler_redaction-v0.1.10) - 2025-04-10

### Other

- update Cargo.toml dependencies

## [0.1.9](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.8...rattler_redaction-v0.1.9) - 2025-04-04

### Other

- update Cargo.toml dependencies

## [0.1.8](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.7...rattler_redaction-v0.1.8) - 2025-03-04

### Other

- update Cargo.toml dependencies

## [0.1.7](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.6...rattler_redaction-v0.1.7) - 2025-02-27

### Added

- Use `opendal` in `rattler-index` and add executable (#1076)

## [0.1.6](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.5...rattler_redaction-v0.1.6) - 2025-01-08

### Other

- update Cargo.toml dependencies

## [0.1.5](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.4...rattler_redaction-v0.1.5) - 2024-12-17

### Other

- update Cargo.toml dependencies

## [0.1.4](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.3...rattler_redaction-v0.1.4) - 2024-11-30

### Other

- update Cargo.toml dependencies

## [0.1.3](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.2...rattler_redaction-v0.1.3) - 2024-11-04

### Other

- update Cargo.toml dependencies

## [0.1.2](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.1...rattler_redaction-v0.1.2) - 2024-09-05

### Fixed
- typos ([#849](https://github.com/conda/rattler/pull/849))

## [0.1.1](https://github.com/conda/rattler/compare/rattler_redaction-v0.1.0...rattler_redaction-v0.1.1) - 2024-08-15

### Fixed
- move more links to the conda org from conda-incubator ([#816](https://github.com/conda/rattler/pull/816))
- use conda-incubator

### Other
- change links from conda-incubator to conda ([#813](https://github.com/conda/rattler/pull/813))
- update banner ([#808](https://github.com/conda/rattler/pull/808))
