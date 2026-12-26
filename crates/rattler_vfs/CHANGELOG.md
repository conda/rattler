# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0](https://github.com/conda/rattler/compare/rattler_vfs-v0.3.0...rattler_vfs-v0.4.0) - 2026-12-26

### Fixed

- *(conda-types)* [**breaking**] harden paths in paths.json and enforce normalization ([#3400](https://github.com/conda/rattler/pull/3400))

## [0.3.0](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.10...rattler_vfs-v0.3.0) - 2026-12-17

### Added

- *(conda_version)* [**breaking**] add strict and lenient parse modes to versions ([#3399](https://github.com/conda/rattler/pull/3399))

## [0.2.10](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.9...rattler_vfs-v0.2.10) - 2026-12-16

### Other

- *(ci)* Update Rust crate windows to 0.101 ([#3370](https://github.com/conda/rattler/pull/3370))

## [0.2.9](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.8...rattler_vfs-v0.2.9) - 2026-12-14

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_cache, rattler, rattler_lock

## [0.2.8](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.7...rattler_vfs-v0.2.8) - 2026-12-10

### Other

- updated the following local packages: rattler_networking, rattler_cache, rattler

## [0.2.7](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.6...rattler_vfs-v0.2.7) - 2026-12-10

### Other

- *(ci)* Update Rust crate fuser to 0.19 ([#3310](https://github.com/conda/rattler/pull/3310))

## [0.2.6](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.5...rattler_vfs-v0.2.6) - 2026-12-03

### Other

- updated the following local packages: rattler_conda_types, rattler, rattler_lock, rattler_networking, rattler_cache

## [0.2.5](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.4...rattler_vfs-v0.2.5) - 2026-12-02

### Other

- *(ci)* Update dependency rust-src to ~=1.100.0 ([#3259](https://github.com/conda/rattler/pull/3259))
- remove unused dependencies ([#3217](https://github.com/conda/rattler/pull/3217))

## [0.2.4](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.3...rattler_vfs-v0.2.4) - 2026-11-16

### Other

- update Cargo.toml dependencies

## [0.2.3](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.2...rattler_vfs-v0.2.3) - 2026-11-12

### Other

- *(exec)* faster `--dematerialized` environments with a writable overlay ([#3139](https://github.com/conda/rattler/pull/3139))

## [0.2.2](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.1...rattler_vfs-v0.2.2) - 2026-11-06

### Added

- *(exec)* mount temporary environments via rattler_vfs ([#2618](https://github.com/conda/rattler/pull/2618))

## [0.2.1](https://github.com/conda/rattler/compare/rattler_vfs-v0.2.0...rattler_vfs-v0.2.1) - 2026-11-04

### Other

- *(ci)* Update Rust crate nfs3_server to 0.11 ([#3066](https://github.com/conda/rattler/pull/3066))

## [0.2.0](https://github.com/conda/rattler/compare/rattler_vfs-v0.1.4...rattler_vfs-v0.2.0) - 2026-11-02

### Other

- *(rattler_vfs)* ergonomics, typed errors & perf ([#2808](https://github.com/conda/rattler/pull/2808))

## [0.1.4](https://github.com/conda/rattler/compare/rattler_vfs-v0.1.3...rattler_vfs-v0.1.4) - 2026-10-30

### Fixed

- *(rattler_vfs)* correctness & security fixes ([#2807](https://github.com/conda/rattler/pull/2807))

### Other

- *(ci)* Update Rust crate fuser to 0.18 ([#3054](https://github.com/conda/rattler/pull/3054))

## [0.1.3](https://github.com/conda/rattler/compare/rattler_vfs-v0.1.2...rattler_vfs-v0.1.3) - 2026-10-30

### Other

- updated the following local packages: rattler, rattler_cache, rattler_lock

## [0.1.2](https://github.com/conda/rattler/compare/rattler_vfs-v0.1.1...rattler_vfs-v0.1.2) - 2026-10-28

### Other

- updated the following local packages: rattler_cache, rattler, rattler_networking, rattler_lock

## [0.1.1](https://github.com/conda/rattler/compare/rattler_vfs-v0.1.0...rattler_vfs-v0.1.1) - 2026-10-27

### Other

- updated the following local packages: rattler_conda_types, rattler_networking, rattler_lock, rattler_cache, rattler

## [0.1.0](https://github.com/conda/rattler/compare/rattler_vfs-v0.0.0...rattler_vfs-v0.1.0) - 2026-10-23

### Added

- add rattler_vfs crate ([#2566](https://github.com/conda/rattler/pull/2566))
- add rattler_virtual_package_detectors ([#2863](https://github.com/conda/rattler/pull/2863))
- add standalone Sigstore attestation verification ([#2794](https://github.com/conda/rattler/pull/2794))
- channel index options (TOML) for `rattler-index` ([#2390](https://github.com/conda/rattler/pull/2390))
- better readme ([#118](https://github.com/conda/rattler/pull/118))
- replace zulip with discord ([#116](https://github.com/conda/rattler/pull/116))
- move all conda types to seperate crate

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

- Added a getting started explainer to README ([#2334](https://github.com/conda/rattler/pull/2334))
- update README.md with new banner image ([#1926](https://github.com/conda/rattler/pull/1926))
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
