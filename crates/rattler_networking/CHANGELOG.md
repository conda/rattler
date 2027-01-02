# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.34.17](https://github.com/conda/rattler/compare/rattler_networking-v0.34.16...rattler_networking-v0.34.17) - 2027-01-02

### Fixed

- *(networking)* check parsed host for localhost in S3 endpoint URL ([#3459](https://github.com/conda/rattler/pull/3459))

## [0.34.16](https://github.com/conda/rattler/compare/rattler_networking-v0.34.15...rattler_networking-v0.34.16) - 2026-12-17

### Other

- updated the following local packages: rattler_config

## [0.34.15](https://github.com/conda/rattler/compare/rattler_networking-v0.34.14...rattler_networking-v0.34.15) - 2026-12-16

### Other

- updated the following local packages: rattler_config

## [0.34.14](https://github.com/conda/rattler/compare/rattler_networking-v0.34.13...rattler_networking-v0.34.14) - 2026-12-14

### Fixed

- *(networking)* read each host's credentials once for concurrent lookups ([#3361](https://github.com/conda/rattler/pull/3361))
- *(networking)* detect Cloudflare R2 endpoint URLs for force_path_style ([#3345](https://github.com/conda/rattler/pull/3345))

## [0.34.13](https://github.com/conda/rattler/compare/rattler_networking-v0.34.12...rattler_networking-v0.34.13) - 2026-12-10

### Fixed

- Defer trusted publishing client creation ([#3322](https://github.com/conda/rattler/pull/3322))

## [0.34.12](https://github.com/conda/rattler/compare/rattler_networking-v0.34.11...rattler_networking-v0.34.12) - 2026-12-10

### Fixed

- *(networking)* preserve explicit ports in OCI registry URLs ([#3337](https://github.com/conda/rattler/pull/3337))
- respect umask for persisted prefix records and caches ([#3205](https://github.com/conda/rattler/pull/3205))

## [0.34.11](https://github.com/conda/rattler/compare/rattler_networking-v0.34.10...rattler_networking-v0.34.11) - 2026-12-03

### Other

- updated the following local packages: rattler_config

## [0.34.10](https://github.com/conda/rattler/compare/rattler_networking-v0.34.9...rattler_networking-v0.34.10) - 2026-12-02

### Other

- *(ci)* Update dependency rust-src to ~=1.100.0 ([#3259](https://github.com/conda/rattler/pull/3259))

## [0.34.9](https://github.com/conda/rattler/compare/rattler_networking-v0.34.8...rattler_networking-v0.34.9) - 2026-11-12

### Other

- updated the following local packages: rattler_config

## [0.34.8](https://github.com/conda/rattler/compare/rattler_networking-v0.34.7...rattler_networking-v0.34.8) - 2026-11-06

### Other

- update Cargo.toml dependencies

## [0.34.7](https://github.com/conda/rattler/compare/rattler_networking-v0.34.6...rattler_networking-v0.34.7) - 2026-11-04

### Other

- updated the following local packages: rattler_config

## [0.34.6](https://github.com/conda/rattler/compare/rattler_networking-v0.34.5...rattler_networking-v0.34.6) - 2026-11-02

### Other

- updated the following local packages: rattler_config

## [0.34.5](https://github.com/conda/rattler/compare/rattler_networking-v0.34.4...rattler_networking-v0.34.5) - 2026-10-30

### Other

- update Cargo.toml dependencies

## [0.34.4](https://github.com/conda/rattler/compare/rattler_networking-v0.34.3...rattler_networking-v0.34.4) - 2026-10-28

### Other

- updated the following local packages: rattler_config

## [0.34.3](https://github.com/conda/rattler/compare/rattler_networking-v0.34.2...rattler_networking-v0.34.3) - 2026-10-27

### Other

- update Cargo.toml dependencies

## [0.34.2](https://github.com/conda/rattler/compare/rattler_networking-v0.34.1...rattler_networking-v0.34.2) - 2026-10-16

### Other

- updated the following local packages: rattler_config

## [0.34.1](https://github.com/conda/rattler/compare/rattler_networking-v0.34.0...rattler_networking-v0.34.1) - 2026-10-13

### Added

- *(rattler_networking)* fetch sharded repodata from OCI mirrors ([#2855](https://github.com/conda/rattler/pull/2855))

## [0.34.0](https://github.com/conda/rattler/compare/rattler_networking-v0.33.1...rattler_networking-v0.34.0) - 2026-10-09

### Added

- *(auth)* [**breaking**] reuse host credentials for explicit API origins ([#2920](https://github.com/conda/rattler/pull/2920))

## [0.33.1](https://github.com/conda/rattler/compare/rattler_networking-v0.33.0...rattler_networking-v0.33.1) - 2026-10-07

### Other

- bump rust to 1.98.1 ([#2906](https://github.com/conda/rattler/pull/2906))

## [0.33.0](https://github.com/conda/rattler/compare/rattler_networking-v0.32.1...rattler_networking-v0.33.0) - 2026-10-06

### Added

- *(auth)* [**breaking**] Add RFC 8693 workload-identity login ([#2897](https://github.com/conda/rattler/pull/2897))

## [0.32.1](https://github.com/conda/rattler/compare/rattler_networking-v0.32.0...rattler_networking-v0.32.1) - 2026-10-05

### Added

- add rattler_virtual_package_detectors ([#2863](https://github.com/conda/rattler/pull/2863))

## [0.32.0](https://github.com/conda/rattler/compare/rattler_networking-v0.31.0...rattler_networking-v0.32.0) - 2026-10-05

### Added

- *(auth)* support audiences in existing OAuth flows ([#2880](https://github.com/conda/rattler/pull/2880))

## [0.31.0](https://github.com/conda/rattler/compare/rattler_networking-v0.30.10...rattler_networking-v0.31.0) - 2026-09-29

### Added

- *(networking)* [**breaking**] let the S3 middleware sign with a credential provider ([#2848](https://github.com/conda/rattler/pull/2848))

### Fixed

- *(rattler_networking)* report sharded repodata as a 404 instead of erroring ([#2733](https://github.com/conda/rattler/pull/2733))

### Other

- *(networking)* [**breaking**] replace anyhow with typed thiserror ([#2869](https://github.com/conda/rattler/pull/2869))
- *(s3)* [**breaking**] replace force_path_style with addressing_style ([#2843](https://github.com/conda/rattler/pull/2843))

## [0.30.10](https://github.com/conda/rattler/compare/rattler_networking-v0.30.9...rattler_networking-v0.30.10) - 2026-09-23

### Added

- add standalone Sigstore attestation verification ([#2794](https://github.com/conda/rattler/pull/2794))

## [0.30.9](https://github.com/conda/rattler/compare/rattler_networking-v0.30.8...rattler_networking-v0.30.9) - 2026-09-17

### Other

- updated the following local packages: rattler_config

## [0.30.8](https://github.com/conda/rattler/compare/rattler_networking-v0.30.7...rattler_networking-v0.30.8) - 2026-08-27

### Other

- updated the following local packages: rattler_config

## [0.30.7](https://github.com/conda/rattler/compare/rattler_networking-v0.30.6...rattler_networking-v0.30.7) - 2026-08-26

### Other

- updated the following local packages: rattler_config

## [0.30.6](https://github.com/conda/rattler/compare/rattler_networking-v0.30.5...rattler_networking-v0.30.6) - 2026-08-21

### Other

- updated the following local packages: rattler_config

## [0.30.5](https://github.com/conda/rattler/compare/rattler_networking-v0.30.4...rattler_networking-v0.30.5) - 2026-08-15

### Fixed

- *(rattler_networking)* retry a digest-addressed OCI blob 404 through the manifest ([#2653](https://github.com/conda/rattler/pull/2653))

## [0.30.4](https://github.com/conda/rattler/compare/rattler_networking-v0.30.3...rattler_networking-v0.30.4) - 2026-08-11

### Fixed

- *(rattler_networking)* report a missing OCI manifest as a 404 instead of erroring ([#2651](https://github.com/conda/rattler/pull/2651))
- follow the OCI registry's WWW-Authenticate challenge ([#2628](https://github.com/conda/rattler/pull/2628))

## [0.30.3](https://github.com/conda/rattler/compare/rattler_networking-v0.30.2...rattler_networking-v0.30.3) - 2026-07-24

### Other

- updated the following local packages: rattler_config

## [0.30.2](https://github.com/conda/rattler/compare/rattler_networking-v0.30.1...rattler_networking-v0.30.2) - 2026-07-14

### Other

- update Cargo.toml dependencies

## [0.30.1](https://github.com/conda/rattler/compare/rattler_networking-v0.30.0...rattler_networking-v0.30.1) - 2026-07-09

### Fixed

- make Windows keyring credential search use a valid regex ([#2564](https://github.com/conda/rattler/pull/2564))

### Other

- make the extension mechanism reliable and self-serving ([#2557](https://github.com/conda/rattler/pull/2557))

### Added

- `MirrorMiddleware::from_config`, `s3_middleware::compute_s3_config_from_config` and the new `proxy::proxies_from_config` helper (feature `rattler_config`) build middlewares / reqwest proxies directly from the shared rattler configuration (`CommonConfig`; any `&ConfigBase<T>` coerces into it).

## [0.30.0](https://github.com/conda/rattler/compare/rattler_networking-v0.29.0...rattler_networking-v0.30.0) - 2026-06-26

### Added

- add offline mode to rattler CLI ([#2537](https://github.com/conda/rattler/pull/2537))

### Fixed

- coalesce concurrent OAuth token refresh ([#2522](https://github.com/conda/rattler/pull/2522))

## [0.29.0](https://github.com/conda/rattler/compare/rattler_networking-v0.28.1...rattler_networking-v0.29.0) - 2026-06-17

### Added

- [**breaking**] challenge-reactive AuthChallengeMiddleware with prefix.dev OIDC wiring ([#2504](https://github.com/conda/rattler/pull/2504))
- improved logout experience ([#2457](https://github.com/conda/rattler/pull/2457))

## [0.28.1](https://github.com/conda/rattler/compare/rattler_networking-v0.28.0...rattler_networking-v0.28.1) - 2026-06-09

### Other

- updated the following local packages: rattler_config

## [0.28.0](https://github.com/conda/rattler/compare/rattler_networking-v0.27.2...rattler_networking-v0.28.0) - 2026-06-02

### Added

- add auth status command and update to keyring-core ([#2448](https://github.com/conda/rattler/pull/2448))

### Fixed

- make sdist PEP 625 conformant and trim test data ([#2470](https://github.com/conda/rattler/pull/2470))

### Other

- update some crates (sigstore, md5, sha2, ...) ([#2444](https://github.com/conda/rattler/pull/2444))

## [0.27.2](https://github.com/conda/rattler/compare/rattler_networking-v0.27.1...rattler_networking-v0.27.2) - 2026-05-19

### Other

- updated the following local packages: rattler_config

## [0.27.1](https://github.com/conda/rattler/compare/rattler_networking-v0.27.0...rattler_networking-v0.27.1) - 2026-05-19

### Added

- channel index options (TOML) for `rattler-index` ([#2390](https://github.com/conda/rattler/pull/2390))
- add trusted publisher middleware in rattler_networking ([#2426](https://github.com/conda/rattler/pull/2426))

## [0.27.0](https://github.com/conda/rattler/compare/rattler_networking-v0.26.12...rattler_networking-v0.27.0) - 2026-05-13

### Other

- bump Rust edition to 2024 ([#2429](https://github.com/conda/rattler/pull/2429))
- remove reqwest 0.12 ([#2427](https://github.com/conda/rattler/pull/2427))
- upgrade reqwest to 0.13 and bump related crates ([#2419](https://github.com/conda/rattler/pull/2419))

## [0.26.12](https://github.com/conda/rattler/compare/rattler_networking-v0.26.11...rattler_networking-v0.26.12) - 2026-05-07

### Added

- add oauth default login ([#2402](https://github.com/conda/rattler/pull/2402))

## [0.26.11](https://github.com/conda/rattler/compare/rattler_networking-v0.26.10...rattler_networking-v0.26.11) - 2026-05-01

### Other

- updated the following local packages: rattler_config

## [0.26.10](https://github.com/conda/rattler/compare/rattler_networking-v0.26.9...rattler_networking-v0.26.10) - 2026-04-30

### Other

- Added a getting started explainer to README ([#2334](https://github.com/conda/rattler/pull/2334))

## [0.26.9](https://github.com/conda/rattler/compare/rattler_networking-v0.26.8...rattler_networking-v0.26.9) - 2026-04-13

### Fixed

- warn when $NETRC points to a missing or invalid file ([#2330](https://github.com/conda/rattler/pull/2330))

## [0.26.8](https://github.com/conda/rattler/compare/rattler_networking-v0.26.7...rattler_networking-v0.26.8) - 2026-04-08

### Other

- updated the following local packages: rattler_config

## [0.26.7](https://github.com/conda/rattler/compare/rattler_networking-v0.26.6...rattler_networking-v0.26.7) - 2026-04-07

### Other

- updated the following local packages: rattler_config

## [0.26.6](https://github.com/conda/rattler/compare/rattler_networking-v0.26.5...rattler_networking-v0.26.6) - 2026-03-25

### Other

- updated the following local packages: rattler_config

## [0.26.5](https://github.com/conda/rattler/compare/rattler_networking-v0.26.4...rattler_networking-v0.26.5) - 2026-03-20

### Other

- updated the following local packages: rattler_config

## [0.26.4](https://github.com/conda/rattler/compare/rattler_networking-v0.26.3...rattler_networking-v0.26.4) - 2026-03-18

### Other

- update Cargo.toml dependencies

## [0.26.3](https://github.com/conda/rattler/compare/rattler_networking-v0.26.2...rattler_networking-v0.26.3) - 2026-03-16

### Fixed

- fall back to AWS SDK credential chain for S3 when no rattler credentials ([#2222](https://github.com/conda/rattler/pull/2222))
- preserve mirror URL path when rewriting requests ([#2183](https://github.com/conda/rattler/pull/2183))
- replace panicking unwrap/expect in mirror, S3, and GCS middleware ([#2216](https://github.com/conda/rattler/pull/2216))
- replace panicking unwraps in `OCIUrl::new` ([#2162](https://github.com/conda/rattler/pull/2162))
- *(networking)* cache GCS OAuth2 token across requests ([#2114](https://github.com/conda/rattler/pull/2114))

## [0.26.2](https://github.com/conda/rattler/compare/rattler_networking-v0.26.1...rattler_networking-v0.26.2) - 2026-02-25

### Fixed

- reuse reqwest client in OCI middleware ([#2089](https://github.com/conda/rattler/pull/2089))

## [0.26.1](https://github.com/conda/rattler/compare/rattler_networking-v0.26.0...rattler_networking-v0.26.1) - 2026-02-20

### Other

- updated the following local packages: rattler_config

## [0.26.0](https://github.com/conda/rattler/compare/rattler_networking-v0.25.33...rattler_networking-v0.26.0) - 2026-02-19

### Added

- add OAuth/OIDC authentication support ([#2049](https://github.com/conda/rattler/pull/2049))

### Fixed

- gracefully handle missing `$HOME` in file backend ([#2065](https://github.com/conda/rattler/pull/2065))
- cache negative credential lookups in auth middleware ([#2055](https://github.com/conda/rattler/pull/2055))

### Other

- Typo and clippy fixes ([#2047](https://github.com/conda/rattler/pull/2047))
- [**breaking**] remove support for JLAP ([#2038](https://github.com/conda/rattler/pull/2038))

## [0.25.33](https://github.com/conda/rattler/compare/rattler_networking-v0.25.32...rattler_networking-v0.25.33) - 2026-02-04

### Other

- updated the following local packages: rattler_config

## [0.25.32](https://github.com/conda/rattler/compare/rattler_networking-v0.25.31...rattler_networking-v0.25.32) - 2026-01-22

### Other

- updated the following local packages: rattler_config

## [0.25.31](https://github.com/baszalmstra/rattler/compare/rattler_networking-v0.25.30...rattler_networking-v0.25.31) - 2026-01-22

### Fixed

- changelog

## [0.25.30](https://github.com/conda/rattler/compare/rattler_networking-v0.25.29...rattler_networking-v0.25.30) - 2026-01-22

### Other

- updated the following local packages: rattler_config

## [0.25.29](https://github.com/conda/rattler/compare/rattler_networking-v0.25.28...rattler_networking-v0.25.29) - 2025-12-18

### Other

- update README.md with new banner image ([#1926](https://github.com/conda/rattler/pull/1926))

## [0.25.28](https://github.com/conda/rattler/compare/rattler_networking-v0.25.27...rattler_networking-v0.25.28) - 2025-12-08

### Other

- update Cargo.toml dependencies

## [0.25.27](https://github.com/conda/rattler/compare/rattler_networking-v0.25.26...rattler_networking-v0.25.27) - 2025-11-27

### Added

- enable credentials-login for aws new login functionality ([#1891](https://github.com/conda/rattler/pull/1891))

## [0.25.26](https://github.com/conda/rattler/compare/rattler_networking-v0.25.25...rattler_networking-v0.25.26) - 2025-11-25

### Other

- updated the following local packages: rattler_config

## [0.25.25](https://github.com/conda/rattler/compare/rattler_networking-v0.25.24...rattler_networking-v0.25.25) - 2025-11-22

### Other

- updated the following local packages: rattler_config

## [0.25.24](https://github.com/conda/rattler/compare/rattler_networking-v0.25.23...rattler_networking-v0.25.24) - 2025-11-20

### Other

- updated the following local packages: rattler_config

## [0.25.23](https://github.com/conda/rattler/compare/rattler_networking-v0.25.22...rattler_networking-v0.25.23) - 2025-11-19

### Other

- updated the following local packages: rattler_config

## [0.25.22](https://github.com/conda/rattler/compare/rattler_networking-v0.25.21...rattler_networking-v0.25.22) - 2025-11-13

### Added

- expose crate features on docs.rs ([#1835](https://github.com/conda/rattler/pull/1835))

### Fixed

- omit `sha256_in_prefix` when equal to `sha256` ([#1812](https://github.com/conda/rattler/pull/1812))

## [0.25.21](https://github.com/conda/rattler/compare/rattler_networking-v0.25.20...rattler_networking-v0.25.21) - 2025-10-28

### Other

- updated the following local packages: rattler_config

## [0.25.20](https://github.com/conda/rattler/compare/rattler_networking-v0.25.19...rattler_networking-v0.25.20) - 2025-10-18

### Other

- updated the following local packages: rattler_config

## [0.25.19](https://github.com/conda/rattler/compare/rattler_networking-v0.25.18...rattler_networking-v0.25.19) - 2025-10-17

### Other

- updated the following local packages: rattler_config

## [0.25.18](https://github.com/conda/rattler/compare/rattler_networking-v0.25.17...rattler_networking-v0.25.18) - 2025-10-14

### Fixed

- retry policy for indexing operations ([#1745](https://github.com/conda/rattler/pull/1745))

## [0.25.17](https://github.com/conda/rattler/compare/rattler_networking-v0.25.16...rattler_networking-v0.25.17) - 2025-10-13

### Other

- small bearer token improvements ([#1727](https://github.com/conda/rattler/pull/1727))

## [0.25.16](https://github.com/conda/rattler/compare/rattler_networking-v0.25.15...rattler_networking-v0.25.16) - 2025-10-07

### Other

- bump aws dependencies ([#1315](https://github.com/conda/rattler/pull/1315))

## [0.25.15](https://github.com/conda/rattler/compare/rattler_networking-v0.25.14...rattler_networking-v0.25.15) - 2025-10-03

### Other

- updated the following local packages: rattler_config

## [0.25.14](https://github.com/conda/rattler/compare/rattler_networking-v0.25.13...rattler_networking-v0.25.14) - 2025-09-30

### Other

- add LazyClient to late initialize the reqwest client ([#1687](https://github.com/conda/rattler/pull/1687))

## [0.25.13](https://github.com/conda/rattler/compare/rattler_networking-v0.25.12...rattler_networking-v0.25.13) - 2025-09-05

### Other

- updated the following local packages: rattler_config

## [0.25.12](https://github.com/conda/rattler/compare/rattler_networking-v0.25.11...rattler_networking-v0.25.12) - 2025-09-04

### Added

- derive default credentials from aws sdk ([#1629](https://github.com/conda/rattler/pull/1629))

## [0.25.11](https://github.com/conda/rattler/compare/rattler_networking-v0.25.10...rattler_networking-v0.25.11) - 2025-09-02

### Other

- updated the following local packages: rattler_config

## [0.25.10](https://github.com/conda/rattler/compare/rattler_networking-v0.25.9...rattler_networking-v0.25.10) - 2025-08-15

### Other

- updated the following local packages: rattler_config

## [0.25.9](https://github.com/conda/rattler/compare/rattler_networking-v0.25.8...rattler_networking-v0.25.9) - 2025-08-12

### Other

- update Cargo.toml dependencies

## [0.25.8](https://github.com/conda/rattler/compare/rattler_networking-v0.25.7...rattler_networking-v0.25.8) - 2025-07-23

### Other

- updated the following local packages: rattler_config

## [0.25.7](https://github.com/conda/rattler/compare/rattler_networking-v0.25.6...rattler_networking-v0.25.7) - 2025-07-21

### Other

- updated the following local packages: rattler_config

## [0.25.6](https://github.com/conda/rattler/compare/rattler_networking-v0.25.5...rattler_networking-v0.25.6) - 2025-07-14

### Other

- updated the following local packages: rattler_config

## [0.25.5](https://github.com/conda/rattler/compare/rattler_networking-v0.25.4...rattler_networking-v0.25.5) - 2025-07-09

### Other

- updated the following local packages: rattler_config

## [0.25.4](https://github.com/conda/rattler/compare/rattler_networking-v0.25.3...rattler_networking-v0.25.4) - 2025-07-01

### Fixed

- *(ci)* run pre-commit-run for all files ([#1481](https://github.com/conda/rattler/pull/1481))

### Other

- *(ci)* Update Rust crate google-cloud-auth to 0.21.0 ([#1461](https://github.com/conda/rattler/pull/1461))

## [0.25.3](https://github.com/conda/rattler/compare/rattler_networking-v0.25.2...rattler_networking-v0.25.3) - 2025-06-26

### Other

- updated the following local packages: rattler_config

## [0.25.2](https://github.com/conda/rattler/compare/rattler_networking-v0.25.1...rattler_networking-v0.25.2) - 2025-06-25

### Added

- *(rattler_index)* Use rattler_config ([#1466](https://github.com/conda/rattler/pull/1466))

## [0.25.1](https://github.com/conda/rattler/compare/rattler_networking-v0.25.0...rattler_networking-v0.25.1) - 2025-06-23

### Added

- add `rattler_config` crate (derived from `pixi_config`) ([#1389](https://github.com/conda/rattler/pull/1389))
- make rattler_networking system integration optional ([#1381](https://github.com/conda/rattler/pull/1381))

### Fixed

- reduce s3 into to trace ([#1395](https://github.com/conda/rattler/pull/1395))

### Other

- update npm name ([#1368](https://github.com/conda/rattler/pull/1368))
- update readme ([#1364](https://github.com/conda/rattler/pull/1364))

## [0.25.0](https://github.com/conda/rattler/compare/rattler_networking-v0.24.0...rattler_networking-v0.25.0) - 2025-05-23

### Fixed

- consistent usage of rustls-tls / native-tls feature ([#1324](https://github.com/conda/rattler/pull/1324))

## [0.24.0](https://github.com/conda/rattler/compare/rattler_networking-v0.23.0...rattler_networking-v0.24.0) - 2025-05-16

### Other

- update dependencies of js-rattler and py-rattler as well ([#1317](https://github.com/conda/rattler/pull/1317))
- update GCS authentication ([#1314](https://github.com/conda/rattler/pull/1314))

## [0.23.0](https://github.com/conda/rattler/compare/rattler_networking-v0.22.12...rattler_networking-v0.23.0) - 2025-05-03

### Added

- Add MemoryStorage as authentication backend ([#1265](https://github.com/conda/rattler/pull/1265))

## [0.22.12](https://github.com/conda/rattler/compare/rattler_networking-v0.22.11...rattler_networking-v0.22.12) - 2025-04-10

### Other

- update Cargo.toml dependencies

## [0.22.11](https://github.com/conda/rattler/compare/rattler_networking-v0.22.10...rattler_networking-v0.22.11) - 2025-04-04

### Other

- add the remove_from_backup function and update the prefix ([#1155](https://github.com/conda/rattler/pull/1155))
- fix js bindings ([#1203](https://github.com/conda/rattler/pull/1203))

## [0.22.10](https://github.com/conda/rattler/compare/rattler_networking-v0.22.9...rattler_networking-v0.22.10) - 2025-03-14

### Other

- update Cargo.toml dependencies

## [0.22.9](https://github.com/conda/rattler/compare/rattler_networking-v0.22.8...rattler_networking-v0.22.9) - 2025-03-10

### Other

- update Cargo.toml dependencies

## [0.22.8](https://github.com/conda/rattler/compare/rattler_networking-v0.22.7...rattler_networking-v0.22.8) - 2025-03-04

### Added

- *(js)* compile `rattler_solve` and `rattler_repodata_gateway` ([#1108](https://github.com/conda/rattler/pull/1108))

## [0.22.7](https://github.com/conda/rattler/compare/rattler_networking-v0.22.6...rattler_networking-v0.22.7) - 2025-02-28

### Fixed

- R2 key names in tests (#1115)

## [0.22.6](https://github.com/conda/rattler/compare/rattler_networking-v0.22.5...rattler_networking-v0.22.6) - 2025-02-27

### Fixed

- clippy lint (#1105)

## [0.22.5](https://github.com/conda/rattler/compare/rattler_networking-v0.22.4...rattler_networking-v0.22.5) - 2025-02-25

### Other

- update Cargo.toml dependencies

## [0.22.4](https://github.com/conda/rattler/compare/rattler_networking-v0.22.3...rattler_networking-v0.22.4) - 2025-02-18

### Other

- update dependencies (#1069)

## [0.22.3](https://github.com/conda/rattler/compare/rattler_networking-v0.22.2...rattler_networking-v0.22.3) - 2025-02-06

### Fixed

- use atomic tempfile to persist file credentials instead of locking (#1055)

### Other

- bump rust 1.84.1 (#1053)

## [0.22.2](https://github.com/conda/rattler/compare/rattler_networking-v0.22.1...rattler_networking-v0.22.2) - 2025-02-06

### Fixed

- create parent directories for file storage (#1045)

## [0.22.1](https://github.com/conda/rattler/compare/rattler_networking-v0.22.0...rattler_networking-v0.22.1) - 2025-02-03

### Added

- add S3 support (#1008)

## [0.22.0](https://github.com/conda/rattler/compare/rattler_networking-v0.21.10...rattler_networking-v0.22.0) - 2025-01-23

### Other

- Improve AuthenticationStorage (#1026)

## [0.21.10](https://github.com/conda/rattler/compare/rattler_networking-v0.21.9...rattler_networking-v0.21.10) - 2025-01-08

### Other

- update Cargo.toml dependencies

## [0.21.9](https://github.com/conda/rattler/compare/rattler_networking-v0.21.8...rattler_networking-v0.21.9) - 2024-12-17

### Other

- update Cargo.toml dependencies

## [0.21.8](https://github.com/conda/rattler/compare/rattler_networking-v0.21.7...rattler_networking-v0.21.8) - 2024-12-05

### Fixed

- GCS channels and add test ([#968](https://github.com/conda/rattler/pull/968))

## [0.21.7](https://github.com/conda/rattler/compare/rattler_networking-v0.21.6...rattler_networking-v0.21.7) - 2024-11-30

### Other

- update Cargo.toml dependencies

## [0.21.6](https://github.com/conda/rattler/compare/rattler_networking-v0.21.5...rattler_networking-v0.21.6) - 2024-11-18

### Added

- more setters for about.json and index.json  ([#939](https://github.com/conda/rattler/pull/939))

## [0.21.5](https://github.com/conda/rattler/compare/rattler_networking-v0.21.4...rattler_networking-v0.21.5) - 2024-11-04

### Other

- root constraint shouldnt crash ([#916](https://github.com/conda/rattler/pull/916))
- update all versions of packages ([#886](https://github.com/conda/rattler/pull/886))

## [0.21.4](https://github.com/conda/rattler/compare/rattler_networking-v0.21.3...rattler_networking-v0.21.4) - 2024-09-05

### Fixed
- typos ([#849](https://github.com/conda/rattler/pull/849))

## [0.21.3](https://github.com/conda/rattler/compare/rattler_networking-v0.21.2...rattler_networking-v0.21.3) - 2024-09-03

### Other
- make PackageCache multi-process safe ([#837](https://github.com/conda/rattler/pull/837))

## [0.21.2](https://github.com/conda/rattler/compare/rattler_networking-v0.21.1...rattler_networking-v0.21.2) - 2024-08-16

### Other
- bump keyring to 3.x to bump syn to 2.x ([#823](https://github.com/conda/rattler/pull/823))

## [0.21.1](https://github.com/conda/rattler/compare/rattler_networking-v0.21.0...rattler_networking-v0.21.1) - 2024-08-15

### Fixed
- move more links to the conda org from conda-incubator ([#816](https://github.com/conda/rattler/pull/816))
- use conda-incubator

### Other
- change links from conda-incubator to conda ([#813](https://github.com/conda/rattler/pull/813))
- update banner ([#808](https://github.com/conda/rattler/pull/808))

## [0.21.0](https://github.com/baszalmstra/rattler/compare/rattler_networking-v0.20.10...rattler_networking-v0.21.0) - 2024-08-02

### Fixed
- redact secrets in the `canonical_name` functions ([#801](https://github.com/baszalmstra/rattler/pull/801))

## [0.20.10](https://github.com/conda/rattler/compare/rattler_networking-v0.20.9...rattler_networking-v0.20.10) - 2024-07-15

### Other
- bump dependencies and remove unused ones ([#771](https://github.com/conda/rattler/pull/771))

## [0.20.9](https://github.com/conda/rattler/compare/rattler_networking-v0.20.8...rattler_networking-v0.20.9) - 2024-07-08

### Fixed
- errors should not contain trailing punctuation ([#763](https://github.com/conda/rattler/pull/763))

## [0.20.8](https://github.com/conda/rattler/compare/rattler_networking-v0.20.7...rattler_networking-v0.20.8) - 2024-05-27

### Other
- introducing the installer ([#664](https://github.com/conda/rattler/pull/664))

## [0.20.7](https://github.com/conda/rattler/compare/rattler_networking-v0.20.6...rattler_networking-v0.20.7) - 2024-05-14

### Added
- exclude repodata records based on timestamp ([#654](https://github.com/conda/rattler/pull/654))

## [0.20.6](https://github.com/conda/rattler/compare/rattler_networking-v0.20.5...rattler_networking-v0.20.6) - 2024-05-13

### Added
- high level repodata access ([#560](https://github.com/conda/rattler/pull/560))
- add AuthenticationStorage::from_file() ([#645](https://github.com/conda/rattler/pull/645))

### Other
- update README.md

## [0.20.5](https://github.com/conda/rattler/compare/rattler_networking-v0.20.4...rattler_networking-v0.20.5) - 2024-05-06

### Added
- respect `RATTLER_AUTH_FILE` when using AuthenticationStorage::default() ([#636](https://github.com/conda/rattler/pull/636))

## [0.20.4](https://github.com/conda/rattler/compare/rattler_networking-v0.20.3...rattler_networking-v0.20.4) - 2024-04-30

### Other
- bump py-rattler 0.5.0 ([#629](https://github.com/conda/rattler/pull/629))

## [0.20.3](https://github.com/conda/rattler/compare/rattler_networking-v0.20.2...rattler_networking-v0.20.3) - 2024-04-25

### Added
- Add GCS support for rattler auth ([#605](https://github.com/conda/rattler/pull/605))

## [0.20.2](https://github.com/conda/rattler/compare/rattler_networking-v0.20.1...rattler_networking-v0.20.2) - 2024-04-19

### Added
- enable zst support for OCI registry ([#601](https://github.com/conda/rattler/pull/601))

### Other
- update dependencies incl. reqwest ([#606](https://github.com/conda/rattler/pull/606))

## [0.20.1](https://github.com/baszalmstra/rattler/compare/rattler_networking-v0.20.0...rattler_networking-v0.20.1) - 2024-04-05

### Fixed
- run post-link scripts ([#574](https://github.com/baszalmstra/rattler/pull/574))
- properly fall back to netrc file ([#592](https://github.com/baszalmstra/rattler/pull/592))

## [0.20.0](https://github.com/conda/rattler/compare/rattler_networking-v0.19.2...rattler_networking-v0.20.0) - 2024-03-21

### Fixed
- implement cache for authentication filestorage backend ([#573](https://github.com/conda/rattler/pull/573))

## [0.19.2](https://github.com/conda/rattler/compare/rattler_networking-v0.19.1...rattler_networking-v0.19.2) - 2024-03-14

### Added
- add mirror handling and OCI mirror type ([#553](https://github.com/conda/rattler/pull/553))

### Other
- add pixi badge ([#563](https://github.com/conda/rattler/pull/563))

## [0.19.1](https://github.com/conda/rattler/compare/rattler_networking-v0.19.0...rattler_networking-v0.19.1) - 2024-03-06

### Fixed
- add snapshot test and use btreemap in file backend ([#543](https://github.com/conda/rattler/pull/543))

### Other
- every crate should have its own version ([#557](https://github.com/conda/rattler/pull/557))

## [0.19.0](https://github.com/baszalmstra/rattler/compare/rattler_networking-v0.18.0...rattler_networking-v0.19.0) - 2024-02-26

### Fixed
- redaction ([#539](https://github.com/baszalmstra/rattler/pull/539))
