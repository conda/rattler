# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.5.2](https://github.com/conda/rattler/compare/rattler_s3-v0.5.1...rattler_s3-v0.5.2) - 2026-12-26

### Other

- updated the following local packages: rattler_networking

## [0.5.1](https://github.com/conda/rattler/compare/rattler_s3-v0.5.0...rattler_s3-v0.5.1) - 2026-12-17

### Other

- updated the following local packages: rattler_networking

## [0.5.0](https://github.com/conda/rattler/compare/rattler_s3-v0.4.12...rattler_s3-v0.5.0) - 2026-12-16

### Added

- [**breaking**] update opendal to 0.60 and reqsign to v4 ([#3373](https://github.com/conda/rattler/pull/3373))

## [0.4.12](https://github.com/conda/rattler/compare/rattler_s3-v0.4.11...rattler_s3-v0.4.12) - 2026-12-14

### Other

- updated the following local packages: rattler_networking

## [0.4.11](https://github.com/conda/rattler/compare/rattler_s3-v0.4.10...rattler_s3-v0.4.11) - 2026-12-10

### Other

- updated the following local packages: rattler_networking

## [0.4.10](https://github.com/conda/rattler/compare/rattler_s3-v0.4.9...rattler_s3-v0.4.10) - 2026-12-10

### Other

- updated the following local packages: rattler_networking

## [0.4.9](https://github.com/conda/rattler/compare/rattler_s3-v0.4.8...rattler_s3-v0.4.9) - 2026-12-03

### Other

- updated the following local packages: rattler_networking

## [0.4.8](https://github.com/conda/rattler/compare/rattler_s3-v0.4.7...rattler_s3-v0.4.8) - 2026-12-02

### Other

- *(ci)* Update dependency rust-src to ~=1.100.0 ([#3259](https://github.com/conda/rattler/pull/3259))

## [0.4.7](https://github.com/conda/rattler/compare/rattler_s3-v0.4.6...rattler_s3-v0.4.7) - 2026-11-12

### Other

- updated the following local packages: rattler_networking

## [0.4.6](https://github.com/conda/rattler/compare/rattler_s3-v0.4.5...rattler_s3-v0.4.6) - 2026-11-06

### Other

- updated the following local packages: rattler_networking

## [0.4.5](https://github.com/conda/rattler/compare/rattler_s3-v0.4.4...rattler_s3-v0.4.5) - 2026-11-04

### Other

- updated the following local packages: rattler_networking

## [0.4.4](https://github.com/conda/rattler/compare/rattler_s3-v0.4.3...rattler_s3-v0.4.4) - 2026-11-02

### Other

- updated the following local packages: rattler_networking

## [0.4.3](https://github.com/conda/rattler/compare/rattler_s3-v0.4.2...rattler_s3-v0.4.3) - 2026-10-30

### Other

- updated the following local packages: rattler_networking

## [0.4.2](https://github.com/conda/rattler/compare/rattler_s3-v0.4.1...rattler_s3-v0.4.2) - 2026-10-28

### Other

- updated the following local packages: rattler_networking

## [0.4.1](https://github.com/conda/rattler/compare/rattler_s3-v0.4.0...rattler_s3-v0.4.1) - 2026-10-27

### Other

- updated the following local packages: rattler_networking

## [0.4.0](https://github.com/conda/rattler/compare/rattler_s3-v0.3.7...rattler_s3-v0.4.0) - 2026-10-23

### Changed

- **BREAKING:** `S3CredentialSource::opendal_builder` returns the `opendal` 0.59 `S3` builder; the new `S3CredentialSource::opendal_operator` builds an operator with its own HTTP transport, which `opendal` 0.59 no longer installs by default ([#2979](https://github.com/conda/rattler/pull/2979))

### Other

- bump opendal to 0.59 ([#2979](https://github.com/conda/rattler/pull/2979))

## [0.3.7](https://github.com/conda/rattler/compare/rattler_s3-v0.3.6...rattler_s3-v0.3.7) - 2026-10-16

### Other

- updated the following local packages: rattler_networking

## [0.3.6](https://github.com/conda/rattler/compare/rattler_s3-v0.3.5...rattler_s3-v0.3.6) - 2026-10-13

### Other

- updated the following local packages: rattler_networking

## [0.3.5](https://github.com/conda/rattler/compare/rattler_s3-v0.3.4...rattler_s3-v0.3.5) - 2026-10-09

### Other

- updated the following local packages: rattler_networking

## [0.3.4](https://github.com/conda/rattler/compare/rattler_s3-v0.3.3...rattler_s3-v0.3.4) - 2026-10-07

### Other

- updated the following local packages: rattler_networking

## [0.3.3](https://github.com/conda/rattler/compare/rattler_s3-v0.3.2...rattler_s3-v0.3.3) - 2026-10-06

### Other

- updated the following local packages: rattler_networking

## [0.3.2](https://github.com/conda/rattler/compare/rattler_s3-v0.3.1...rattler_s3-v0.3.2) - 2026-10-05

### Added

- add rattler_virtual_package_detectors ([#2863](https://github.com/conda/rattler/pull/2863))

## [0.3.1](https://github.com/conda/rattler/compare/rattler_s3-v0.3.0...rattler_s3-v0.3.1) - 2026-10-05

### Other

- updated the following local packages: rattler_networking

## [0.3.0](https://github.com/conda/rattler/compare/rattler_s3-v0.2.16...rattler_s3-v0.3.0) - 2026-09-29

### Added

- *(networking)* [**breaking**] let the S3 middleware sign with a credential provider ([#2848](https://github.com/conda/rattler/pull/2848))
- *(s3)* add `S3CredentialSource` that can refresh expiring credentials ([#2846](https://github.com/conda/rattler/pull/2846))

### Other

- *(s3)* [**breaking**] replace force_path_style with addressing_style ([#2843](https://github.com/conda/rattler/pull/2843))

## [0.2.16](https://github.com/conda/rattler/compare/rattler_s3-v0.2.15...rattler_s3-v0.2.16) - 2026-09-23

### Added

- add standalone Sigstore attestation verification ([#2794](https://github.com/conda/rattler/pull/2794))

## [0.2.15](https://github.com/conda/rattler/compare/rattler_s3-v0.2.14...rattler_s3-v0.2.15) - 2026-09-17

### Other

- updated the following local packages: rattler_networking

## [0.2.14](https://github.com/conda/rattler/compare/rattler_s3-v0.2.13...rattler_s3-v0.2.14) - 2026-08-27

### Other

- updated the following local packages: rattler_networking

## [0.2.13](https://github.com/conda/rattler/compare/rattler_s3-v0.2.12...rattler_s3-v0.2.13) - 2026-08-26

### Other

- updated the following local packages: rattler_networking

## [0.2.12](https://github.com/conda/rattler/compare/rattler_s3-v0.2.11...rattler_s3-v0.2.12) - 2026-08-21

### Other

- updated the following local packages: rattler_networking

## [0.2.11](https://github.com/conda/rattler/compare/rattler_s3-v0.2.10...rattler_s3-v0.2.11) - 2026-08-15

### Other

- updated the following local packages: rattler_networking

## [0.2.10](https://github.com/conda/rattler/compare/rattler_s3-v0.2.9...rattler_s3-v0.2.10) - 2026-08-11

### Other

- updated the following local packages: rattler_networking

## [0.2.9](https://github.com/conda/rattler/compare/rattler_s3-v0.2.8...rattler_s3-v0.2.9) - 2026-07-24

### Other

- updated the following local packages: rattler_networking

## [0.2.8](https://github.com/conda/rattler/compare/rattler_s3-v0.2.7...rattler_s3-v0.2.8) - 2026-07-14

### Other

- update Cargo.toml dependencies

## [0.2.7](https://github.com/conda/rattler/compare/rattler_s3-v0.2.6...rattler_s3-v0.2.7) - 2026-07-09

### Other

- updated the following local packages: rattler_networking

## [0.2.6](https://github.com/conda/rattler/compare/rattler_s3-v0.2.5...rattler_s3-v0.2.6) - 2026-06-26

### Other

- updated the following local packages: rattler_networking

## [0.2.5](https://github.com/conda/rattler/compare/rattler_s3-v0.2.4...rattler_s3-v0.2.5) - 2026-06-17

### Other

- updated the following local packages: rattler_networking

## [0.2.4](https://github.com/conda/rattler/compare/rattler_s3-v0.2.3...rattler_s3-v0.2.4) - 2026-06-09

### Other

- update Cargo.toml dependencies

## [0.2.3](https://github.com/conda/rattler/compare/rattler_s3-v0.2.2...rattler_s3-v0.2.3) - 2026-06-02

### Other

- updated the following local packages: rattler_networking

## [0.2.2](https://github.com/conda/rattler/compare/rattler_s3-v0.2.1...rattler_s3-v0.2.2) - 2026-05-19

### Other

- updated the following local packages: rattler_networking

## [0.2.1](https://github.com/conda/rattler/compare/rattler_s3-v0.2.0...rattler_s3-v0.2.1) - 2026-05-19

### Added

- channel index options (TOML) for `rattler-index` ([#2390](https://github.com/conda/rattler/pull/2390))

## [0.2.0](https://github.com/conda/rattler/compare/rattler_s3-v0.1.35...rattler_s3-v0.2.0) - 2026-05-13

### Other

- bump Rust edition to 2024 ([#2429](https://github.com/conda/rattler/pull/2429))
- remove reqwest 0.12 ([#2427](https://github.com/conda/rattler/pull/2427))
- upgrade reqwest to 0.13 and bump related crates ([#2419](https://github.com/conda/rattler/pull/2419))

## [0.1.35](https://github.com/conda/rattler/compare/rattler_s3-v0.1.34...rattler_s3-v0.1.35) - 2026-05-07

### Other

- updated the following local packages: rattler_networking

## [0.1.34](https://github.com/conda/rattler/compare/rattler_s3-v0.1.33...rattler_s3-v0.1.34) - 2026-05-01

### Other

- updated the following local packages: rattler_networking

## [0.1.33](https://github.com/conda/rattler/compare/rattler_s3-v0.1.32...rattler_s3-v0.1.33) - 2026-04-30

### Other

- Added a getting started explainer to README ([#2334](https://github.com/conda/rattler/pull/2334))

## [0.1.32](https://github.com/conda/rattler/compare/rattler_s3-v0.1.31...rattler_s3-v0.1.32) - 2026-04-13

### Other

- updated the following local packages: rattler_networking

## [0.1.31](https://github.com/conda/rattler/compare/rattler_s3-v0.1.30...rattler_s3-v0.1.31) - 2026-04-08

### Other

- updated the following local packages: rattler_networking

## [0.1.30](https://github.com/conda/rattler/compare/rattler_s3-v0.1.29...rattler_s3-v0.1.30) - 2026-04-07

### Other

- updated the following local packages: rattler_networking

## [0.1.29](https://github.com/conda/rattler/compare/rattler_s3-v0.1.28...rattler_s3-v0.1.29) - 2026-03-25

### Other

- updated the following local packages: rattler_networking

## [0.1.28](https://github.com/conda/rattler/compare/rattler_s3-v0.1.27...rattler_s3-v0.1.28) - 2026-03-20

### Other

- updated the following local packages: rattler_networking

## [0.1.27](https://github.com/conda/rattler/compare/rattler_s3-v0.1.26...rattler_s3-v0.1.27) - 2026-03-18

### Other

- updated the following local packages: rattler_networking

## [0.1.26](https://github.com/conda/rattler/compare/rattler_s3-v0.1.25...rattler_s3-v0.1.26) - 2026-03-16

### Other

- updated the following local packages: rattler_networking

## [0.1.25](https://github.com/conda/rattler/compare/rattler_s3-v0.1.24...rattler_s3-v0.1.25) - 2026-02-25

### Other

- updated the following local packages: rattler_networking

## [0.1.24](https://github.com/conda/rattler/compare/rattler_s3-v0.1.23...rattler_s3-v0.1.24) - 2026-02-20

### Other

- updated the following local packages: rattler_networking

## [0.1.23](https://github.com/conda/rattler/compare/rattler_s3-v0.1.22...rattler_s3-v0.1.23) - 2026-02-19

### Other

- updated the following local packages: rattler_networking

## [0.1.22](https://github.com/conda/rattler/compare/rattler_s3-v0.1.21...rattler_s3-v0.1.22) - 2026-02-04

### Other

- updated the following local packages: rattler_networking

## [0.1.21](https://github.com/conda/rattler/compare/rattler_s3-v0.1.20...rattler_s3-v0.1.21) - 2026-01-22

### Other

- updated the following local packages: rattler_networking

## [0.1.20](https://github.com/baszalmstra/rattler/compare/rattler_s3-v0.1.19...rattler_s3-v0.1.20) - 2026-01-22

### Other

- updated the following local packages: rattler_networking

## [0.1.19](https://github.com/conda/rattler/compare/rattler_s3-v0.1.18...rattler_s3-v0.1.19) - 2026-01-22

### Other

- Make s3 optional for rattler_index ([#1965](https://github.com/conda/rattler/pull/1965))

## [0.1.18](https://github.com/conda/rattler/compare/rattler_s3-v0.1.17...rattler_s3-v0.1.18) - 2025-12-18

### Other

- update README.md with new banner image ([#1926](https://github.com/conda/rattler/pull/1926))

## [0.1.17](https://github.com/conda/rattler/compare/rattler_s3-v0.1.16...rattler_s3-v0.1.17) - 2025-12-08

### Other

- updated the following local packages: rattler_networking

## [0.1.16](https://github.com/conda/rattler/compare/rattler_s3-v0.1.15...rattler_s3-v0.1.16) - 2025-11-27

### Added

- enable credentials-login for aws new login functionality ([#1891](https://github.com/conda/rattler/pull/1891))

## [0.1.15](https://github.com/conda/rattler/compare/rattler_s3-v0.1.14...rattler_s3-v0.1.15) - 2025-11-25

### Other

- updated the following local packages: rattler_networking

## [0.1.14](https://github.com/conda/rattler/compare/rattler_s3-v0.1.13...rattler_s3-v0.1.14) - 2025-11-22

### Other

- updated the following local packages: rattler_networking

## [0.1.13](https://github.com/conda/rattler/compare/rattler_s3-v0.1.12...rattler_s3-v0.1.13) - 2025-11-20

### Other

- updated the following local packages: rattler_networking

## [0.1.12](https://github.com/conda/rattler/compare/rattler_s3-v0.1.11...rattler_s3-v0.1.12) - 2025-11-19

### Other

- updated the following local packages: rattler_networking

## [0.1.11](https://github.com/conda/rattler/compare/rattler_s3-v0.1.10...rattler_s3-v0.1.11) - 2025-11-13

### Other

- updated the following local packages: rattler_networking

## [0.1.10](https://github.com/conda/rattler/compare/rattler_s3-v0.1.9...rattler_s3-v0.1.10) - 2025-10-28

### Other

- updated the following local packages: rattler_networking

## [0.1.9](https://github.com/conda/rattler/compare/rattler_s3-v0.1.8...rattler_s3-v0.1.9) - 2025-10-18

### Other

- updated the following local packages: rattler_networking

## [0.1.8](https://github.com/conda/rattler/compare/rattler_s3-v0.1.7...rattler_s3-v0.1.8) - 2025-10-17

### Other

- updated the following local packages: rattler_networking

## [0.1.7](https://github.com/conda/rattler/compare/rattler_s3-v0.1.6...rattler_s3-v0.1.7) - 2025-10-14

### Other

- updated the following local packages: rattler_networking

## [0.1.6](https://github.com/conda/rattler/compare/rattler_s3-v0.1.5...rattler_s3-v0.1.6) - 2025-10-13

### Other

- updated the following local packages: rattler_networking

## [0.1.5](https://github.com/conda/rattler/compare/rattler_s3-v0.1.4...rattler_s3-v0.1.5) - 2025-10-07

### Other

- bump aws dependencies ([#1315](https://github.com/conda/rattler/pull/1315))

## [0.1.4](https://github.com/conda/rattler/compare/rattler_s3-v0.1.3...rattler_s3-v0.1.4) - 2025-10-03

### Other

- updated the following local packages: rattler_networking

## [0.1.3](https://github.com/conda/rattler/compare/rattler_s3-v0.1.2...rattler_s3-v0.1.3) - 2025-09-30

### Other

- updated the following local packages: rattler_networking

## [0.1.2](https://github.com/conda/rattler/compare/rattler_s3-v0.1.1...rattler_s3-v0.1.2) - 2025-09-05

### Other

- updated the following local packages: rattler_networking

## [0.1.1](https://github.com/conda/rattler/compare/rattler_s3-v0.1.0...rattler_s3-v0.1.1) - 2025-09-04

### Other

- updated the following local packages: rattler_networking
