# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.1](https://github.com/conda/rattler/compare/rattler_conda_version-v0.4.0...rattler_conda_version-v0.4.1) - 2027-01-01

### Other

- update Cargo.toml dependencies

## [0.4.0](https://github.com/conda/rattler/compare/rattler_conda_version-v0.3.1...rattler_conda_version-v0.4.0) - 2026-12-17

### Added

- *(conda_version)* [**breaking**] add strict and lenient parse modes to versions ([#3399](https://github.com/conda/rattler/pull/3399))

## [0.3.1](https://github.com/conda/rattler/compare/rattler_conda_version-v0.3.0...rattler_conda_version-v0.3.1) - 2026-12-14

### Fixed

- *(conda_version)* order trailing underscore after letters per CEP 33 ([#3196](https://github.com/conda/rattler/pull/3196)) ([#3199](https://github.com/conda/rattler/pull/3199))

## [0.3.0](https://github.com/conda/rattler/compare/rattler_conda_version-v0.2.2...rattler_conda_version-v0.3.0) - 2026-12-10

### Fixed

- *(conda_version)* [**breaking**] disallow `-` in versions ([#3261](https://github.com/conda/rattler/pull/3261))

## [0.2.2](https://github.com/conda/rattler/compare/rattler_conda_version-v0.2.1...rattler_conda_version-v0.2.2) - 2026-12-02

### Other

- *(ci)* Update dependency rust-src to ~=1.100.0 ([#3259](https://github.com/conda/rattler/pull/3259))

## [0.2.1](https://github.com/conda/rattler/compare/rattler_conda_version-v0.2.0...rattler_conda_version-v0.2.1) - 2026-11-12

### Fixed

- *(version)* treat missing version components as zeros in segments_starts_with ([#2965](https://github.com/conda/rattler/pull/2965))

## [0.2.0](https://github.com/conda/rattler/compare/rattler_conda_version-v0.1.3...rattler_conda_version-v0.2.0) - 2026-10-07

### Fixed

- *(Version)* [**breaking**] fix hash collisions for non-trailing `0` segments ([#2901](https://github.com/conda/rattler/pull/2901))

### Other

- bump rust to 1.98.1 ([#2906](https://github.com/conda/rattler/pull/2906))

## [0.1.3](https://github.com/conda/rattler/compare/rattler_conda_version-v0.1.2...rattler_conda_version-v0.1.3) - 2026-10-05

### Added

- add rattler_virtual_package_detectors ([#2863](https://github.com/conda/rattler/pull/2863))

## [0.1.2](https://github.com/conda/rattler/compare/rattler_conda_version-v0.1.1...rattler_conda_version-v0.1.2) - 2026-09-23

### Added

- add standalone Sigstore attestation verification ([#2794](https://github.com/conda/rattler/pull/2794))

## [0.1.1](https://github.com/conda/rattler/compare/rattler_conda_version-v0.1.0...rattler_conda_version-v0.1.1) - 2026-08-26

### Other

- speed up Resolvo candidate ordering ([#2711](https://github.com/conda/rattler/pull/2711))
