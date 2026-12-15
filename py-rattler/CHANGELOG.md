# Changelog

All notable changes to py-rattler will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.30.2] - 2026-12-15

0.30.1 was never fully published to PyPI, so this release ships its changes too.

### Highlights

**Smaller wheels.** Wheels are now stripped and built with link-time optimization, which makes a full release about a third smaller: most Linux wheels went from 25 to 38 MB down to 17 to 21 MB, in [#3382](https://github.com/conda/rattler/pull/3382).

**Stricter checks on `.conda` archives.** A `.conda` file is a ZIP with one `info-` and one `pkg-` member. Before, a crafted archive could carry extra or duplicate members, so different readers could see different package contents. `install()`, `extract()` and `download_and_extract()` now reject such archives. Packages built by conda-build or rattler-build are not affected. See [GHSA-pfr5-c4rw-gq5h](https://github.com/conda/rattler/security/advisories/GHSA-pfr5-c4rw-gq5h).

**Faster solves.** The bundled solver, resolvo 0.13.2, encodes transitive dependencies more compactly, and solutions don't change. On the conda-forge benchmarks `solve()` got 12% to 65% faster: `python=3.9, numpy` went from 10.9 ms to 5.5 ms, `quetz` from 115 ms to 43 ms and `geopandas` from 295 ms to 103 ms. It also allocates roughly half as much memory.

### Fixed

- `install()` retries a package download when the connection drops mid-transfer, such as on a reset HTTP/2 stream, instead of failing the install, in [#3379](https://github.com/conda/rattler/pull/3379)
- `Version` treats a trailing `_` after letters as part of those letters, as CEP 33 specifies, so `Version("3.7b_") > Version("3.7b")`, `solve()` picks `tmux 3.7b_` for `tmux >=3.7b,<3.7c`, and `Version("1.0dev_").segments()` returns `[[1], [0, "dev_"]]` instead of `[[1], [0, "dev", "_"]]`, in [#3199](https://github.com/conda/rattler/pull/3199)
- `MatchSpec` and `NamelessMatchSpec` keep bracket attributes such as `sha256`, `md5` and `license` on a URL spec like `https://example.com/foo-1.0-0.conda[sha256=...]` instead of dropping them, in [#3138](https://github.com/conda/rattler/pull/3138)
- `Gateway.query()` and `solve()` apply every glob or regex spec that matches a package name instead of only the first, so records that only match a later pattern are returned, in [#3360](https://github.com/conda/rattler/pull/3360)
- `index_fs()` and `index_s3()` re-index a package overwritten with a file of a different size under the same name, instead of keeping the old `sha256`, `md5` and `size` in `repodata.json`, in [#2963](https://github.com/conda/rattler/pull/2963)
- `AuthenticationMiddleware` reads a host's credentials once for concurrent requests, so `install()` from an authenticated channel shows at most one macOS keychain prompt instead of one per download, in [#3361](https://github.com/conda/rattler/pull/3361)
- `S3Middleware` uses path-style requests when `AWS_ENDPOINT_URL` points at a Cloudflare R2 endpoint, in [#3345](https://github.com/conda/rattler/pull/3345)

### Performance

- `solve()` and `solve_with_sparse_repodata()` use resolvo 0.13.2, in [#3376](https://github.com/conda/rattler/pull/3376)

### Security

- `install()`, `extract()` and `download_and_extract()` reject a `.conda` archive that has more than one `info-` or `pkg-` member, whose `info-` and `pkg-` member names don't match, or that repeats a member name, for [GHSA-pfr5-c4rw-gq5h](https://github.com/conda/rattler/security/advisories/GHSA-pfr5-c4rw-gq5h), in [#3298](https://github.com/conda/rattler/pull/3298)

## [0.30.1] - 2026-12-15

Not published to PyPI. Its changes are included in 0.30.2.

## [0.30.0] - 2026-12-10

### Highlights

**Breaking: versions can no longer contain `-`.** Package file names use `-` to separate the name, version and build string, so conda never allowed it inside a version, but `Version()` accepted it. It now raises `InvalidVersionError`. Write `_` instead. Version specs are still lenient by default: `VersionSpec` and `MatchSpec` read a `-` as `_`, so existing dependency strings keep parsing but print differently. With `strict=True` they raise. A `PackageRecord` or repodata entry whose own version contains `-` no longer loads.

```python
Version("1.0_rc1")             # Version("1.0-rc1") raises InvalidVersionError
str(VersionSpec(">=1.2-10"))   # ">=1.2_10", was ">=1.2-10"
```

**Dependencies on `channel::name` resolve.** A record that depends on `conda-forge::zlib` used to make `solve()` fail with `zlib [channel="conda-forge"], for which no candidates were found`, because the gateway looked up a package literally named `conda-forge::zlib`. It now fetches `zlib` and only accepts builds from the named channel (or a mirror whose URL ends in that name). Under the default `ChannelPriority.Strict` this can turn a solve that silently used a higher-priority channel's build into a `SolverError`, which is what the dependency asked for.

**Clearer conflict reports.** When a solve fails, `SolverError` now names the package the requirements disagree on, labels the conflicting requirements, collapses runs of versions into ranges, shows build strings where versions are equal, and ends with the requested specs that caused the conflict:

```text
The following packages are incompatible because they require conflicting versions of bors
├─ (A) bors >=2 can be installed with any of the following options:
│  └─ bors 2.0 | 2.1
...
         └─ bors >=1.0,<=1.2.1, which conflicts with bors >=2 (A)
The conflict comes from these requested packages:
└─ foobar >=2 conflicts with bors >=2
```

**Several security fixes for installs.** `install()` no longer writes channel tokens or passwords into `conda-meta`, rejects a `python_site_packages_path` that points outside the prefix, and `verify_attestation()` checks that an attestation belongs to the package the repodata describes. Upgrade if you install from token-protected channels or channels you don't fully control.

### Changed

- **BREAKING:** `Version()` and `VersionWithSource()` raise `InvalidVersionError` for a version containing `-`, where `Version("1.0-rc1")` used to parse. Lenient `VersionSpec` and `MatchSpec` read `-` as `_`, so `str(VersionSpec(">=1.2-10"))` is now `">=1.2_10"`, and `strict=True` raises, in [#3261](https://github.com/conda/rattler/pull/3261)
- `SolverError` from `solve()` and `solve_with_sparse_repodata()` names the conflicting package, labels conflicting requirements `(A)`, `(B)`, shows version ranges and build strings, and lists the requested specs that conflict, in [#3265](https://github.com/conda/rattler/pull/3265)

### Fixed

- `solve()`, `solve_with_sparse_repodata()`, `Gateway.query(recursive=True)` and `SparseRepoData.load_records_recursive()` fetch dependencies written as `channel::name` and only accept them from that channel, and `PackageName.from_matchspec_str("conda-forge::numpy >=1.0")` returns `numpy` instead of raising, in [#3324](https://github.com/conda/rattler/pull/3324)
- `solve()` and `solve_with_sparse_repodata()` no longer return invalid solutions, or keep packages nobody asked for, when records have conditional dependencies (`; if`, `[when=...]` or extras), by updating resolvo to 0.13.0 in [#3265](https://github.com/conda/rattler/pull/3265)
- `Channel(name, ChannelConfig(alias))` appends the name to the whole alias path when the alias has no trailing slash, so `https://example.jfrog.io/artifactory/api/conda` gives `.../api/conda/conda-forge/` instead of `.../api/conda-forge/`, in [#3284](https://github.com/conda/rattler/pull/3284)
- `RepoData.apply_patches()`, and `index_fs()` and `index_s3()` with `repodata_patch`, delete removed packages from `packages`, `packages.conda` and the `v3` buckets again instead of only listing them under `removed`, which conda and mamba ignore. Channels patched with py-rattler 0.23.2 to 0.29.0 should be re-indexed, in [#3327](https://github.com/conda/rattler/pull/3327)
- `MatchSpec('foo[extras="a,b"]')` and `flags="a,b"` raise `InvalidMatchSpecError` instead of splitting the string; write `extras=[a, b]`, in [#3224](https://github.com/conda/rattler/pull/3224)
- `PackageName("")`, and `PackageName.from_matchspec_str()` on a spec without a name, raise `InvalidPackageNameError` instead of returning an empty name, in [#3285](https://github.com/conda/rattler/pull/3285)
- `CondaArchiveIdentifier.try_from_url()` and direct-URL match specs percent-decode the file name, so `w3m-0.5.3%2Bgit20220429-hfd8a14c_1.conda` has version `0.5.3+git20220429`, in [#3282](https://github.com/conda/rattler/pull/3282)
- `Gateway(per_channel_config=...)` no longer applies a channel's config to channels whose URL only starts with the same text, such as `conda-forge-nightly` for a `conda-forge` key, in [#3237](https://github.com/conda/rattler/pull/3237)
- `OciMiddleware` and `Client.from_config()` keep an explicit port in `oci://` channel URLs, in [#3337](https://github.com/conda/rattler/pull/3337)
- Exceptions in `rattler.exceptions` report `__module__ == "rattler.exceptions"`, so they can be pickled, for example across `multiprocessing`, in [#3308](https://github.com/conda/rattler/pull/3308)
- `install()` respects the umask on Unix for `conda-meta` records and the repodata and virtual package caches, so they are `0644` instead of `0600` under umask `022`, in [#3205](https://github.com/conda/rattler/pull/3205)
- `install()` ignores an empty `RATTLER_CACHE_DIR` instead of caching packages in `pkgs/` under the current directory, in [#3326](https://github.com/conda/rattler/pull/3326)
- `install()` starts every download retry from an empty directory, so files from a failed attempt don't end up in the cached package, in [#3232](https://github.com/conda/rattler/pull/3232)
- `install()` fails at once on permanent I/O errors such as permission denied instead of retrying them, in [#2317](https://github.com/conda/rattler/pull/2317)

### Security

- `str(MatchSpec(...))` and the `conda-meta` records written by `install()` no longer contain URL credentials (user info, `/t/<token>/` segments, query strings): `https://user:secret@prefix.dev/t/tk/conda-forge` is written as `https://prefix.dev/conda-forge/`, in [#3239](https://github.com/conda/rattler/pull/3239)
- `install()` rejects a `python_site_packages_path` that is empty, absolute or contains `..`, which let a channel link noarch Python files outside the prefix, in [#3231](https://github.com/conda/rattler/pull/3231)
- `verify_attestation()` and `install(attestation_policy=...)` reject an attestation when the record's name, version or build differ from its file name, so repodata can't pass one package off as another, in [#3233](https://github.com/conda/rattler/pull/3233)
- `Config.load_from_default_locations()` on Windows skips system-wide config files that are not owned by an administrator, SYSTEM or the current user, or that other users can write, and logs a warning, in [#3283](https://github.com/conda/rattler/pull/3283)
- Error messages mask the signatures and session tokens of S3, CloudFront and GCS presigned URLs (`X-Amz-Signature`, `X-Amz-Security-Token`, `Signature`, `X-Goog-Signature`), in [#3255](https://github.com/conda/rattler/pull/3255)
- Update the bundled `url` crate to 2.5.9 for [GHSA-hrj5-67jp-wqp9](https://github.com/servo/rust-url/security/advisories/GHSA-hrj5-67jp-wqp9). py-rattler does not call the affected `Url::origin()` path, but scanners flag 2.5.8, in [#3234](https://github.com/conda/rattler/pull/3234)

## [0.29.0] - 2026-11-20

### Highlights

**Breaking: every source picks package formats the same way.** Until now only plain `repodata.json` channels dropped a `.tar.bz2` file when the same build was also available as `.conda`. Sharded channels (like conda-forge) and custom `RepoDataSource` implementations returned every file. Now `Gateway.query()`, `Gateway.names()` and `solve()` apply `PackageFormatSelection.PREFER_CONDA` to every source by default. Expect fewer duplicate `.tar.bz2` records from sharded channels. Wheel records from a custom source or a sharded channel are no longer returned unless you ask for them. When a build exists in several formats, the order of preference is now `.conda` > `.whl` > `.tar.bz2`, and the solver uses the same order to break ties. Pass the new `package_format_selection` argument to get the old behavior back or to choose explicitly:

```python
records = await solve(["conda-forge"], ["python"], package_format_selection=PackageFormatSelection.ALL)
await gateway.query([my_source], ["noarch"], ["foo"], package_format_selection=PackageFormatSelection.PREFER_CONDA_WITH_WHL)
```

**Installing wheels from conda channels.** `install()` can now install `.whl` records, such as those returned with `PREFER_CONDA_WITH_WHL`. Each wheel is downloaded and converted into an extracted conda package in the package cache, under `wheels-v<N>/`, and then linked like any other package.

**Solving against what is already installed.** `solve()` and `solve_with_sparse_repodata()` take `additional_packages`: records that are candidates in the solve without being preferred like `locked_packages` or forced like `pinned_packages`. Use it for the records already in a prefix, which may come from channels you no longer pass in.

```python
installed = [PrefixRecord.from_path(p) for p in Path(prefix, "conda-meta").glob("*.json")]
records = await solve(["conda-forge"], ["numpy"], additional_packages=installed)
```

**conda's `disabled` channel priority.** `ChannelPriority.Disabled` ignores channel order entirely. The new `ChannelPriority.VersionFirst` also picks the highest version from any channel, but when two channels have the same version, the earlier channel wins before the build number is compared. That is what conda does with `channel_priority: disabled`.

```python
records = await solve(["conda-forge", "bioconda"], ["samtools"], channel_priority=ChannelPriority.VersionFirst)
```

**Faster solves.** Two independent changes speed up `solve()` and `solve_with_sparse_repodata()`, and neither changes the result of a solve. The bundled solver, resolvo 0.12.2, works out the candidates of each requirement once instead of again for every package that requires it: on 2,000 sampled conda-forge solves the total time dropped by 47%, the median solve from 145 ms to 71 ms and the p95 from 507 ms to 262 ms. On top of that, a version spec is now tested once per version instead of once per build, which helps most for packages with many builds per version: solving `pyarrow` went from 116 ms to 70 ms and `geopandas` from 190 ms to 145 ms, and a separate run of 2,000 sampled conda-forge solves got 17% faster in total.

**Faster indexing of large packages.** `index_fs()` and `index_s3()` read each archive in bulk instead of byte by byte. Indexing `libcudf` (411 MB) went from 8.4 s to 3.8 s and `libcudf-tests` (1.04 GB) from 21.0 s to 9.5 s.

**Cached packages are downloaded once more.** The package cache now stores the sha256 of the archive it actually downloaded, and only reuses an entry for a record with a sha256 when the stored hash matches. Entries written by earlier versions have no such hash, so `install()` fetches them again the first time. Offline, or in a read-only `PackageCacheLayer`, those entries count as missing until a newer version has re-populated the cache.

### Added

- Add `package_format_selection` to `Gateway.query()`, `Gateway.names()` and `solve()`, add `PackageFormatSelection.ALL`, and accept `SparseRepoData` in `Gateway.names()` in [#2887](https://github.com/conda/rattler/pull/2887)
- Install `.whl` records with `install()` by converting them into extracted conda packages in the package cache in [#2964](https://github.com/conda/rattler/pull/2964); scripts from a wheel's `.data/scripts/` run with the environment's Python in [#3039](https://github.com/conda/rattler/pull/3039)
- Add `additional_packages` to `solve()` and `solve_with_sparse_repodata()` in [#2968](https://github.com/conda/rattler/pull/2968)
- Add `ChannelPriority.VersionFirst` in [#2974](https://github.com/conda/rattler/pull/2974)
- Add `SparseRepoData.from_bytes()` to load repodata JSON from memory instead of a file in [#3134](https://github.com/conda/rattler/pull/3134)
- Add `LinkJson`, `NoArchLinks`, `PythonEntryPoints` and `EntryPoint` to read and write `info/link.json` in [#3077](https://github.com/conda/rattler/pull/3077)
- Add `to_json()` to `AboutJson`, `IndexJson`, `PathsJson` and `RunExportsJson`, and `RunExportsJson.is_empty()`, in [#3058](https://github.com/conda/rattler/pull/3058)
- Add `PathsJson.sort()` in [#3019](https://github.com/conda/rattler/pull/3019)
- Add `ArchiveIdentifier`, `CondaArchiveIdentifier` and `CondaArchiveType` to parse and build package archive file names like `python-3.11.0-0.conda` from strings, paths and URLs, in [#3102](https://github.com/conda/rattler/pull/3102)
- Accept `track_features` and `timestamp` in `PackageRecord(...)` in [#3127](https://github.com/conda/rattler/pull/3127)
- `Config` understands `exclude-newer`: a cutoff such as `"7d"`, or a table with a `cutoff` and per-package `exemptions`. `Config.from_toml_with_unused_keys()` no longer lists it as unused, it is in `Config.keys()`, and `Config.set("exclude-newer", "7d")` or `Config.set("exclude-newer.exemptions.ruff", "*")` work and are written by `to_toml()`, in [#3020](https://github.com/conda/rattler/pull/3020), [#3024](https://github.com/conda/rattler/pull/3024) and [#3082](https://github.com/conda/rattler/pull/3082)

### Changed

- **BREAKING:** `Gateway.query()`, `Gateway.names()` and `solve()` apply `PackageFormatSelection.PREFER_CONDA` to sharded channels and custom `RepoDataSource` implementations. These sources used to return every file, so now duplicate `.tar.bz2` builds and all `.whl` records are dropped unless another selection is passed. The preference order is `.conda` > `.whl` > `.tar.bz2`, in [#2887](https://github.com/conda/rattler/pull/2887)
- A config file whose `exclude-newer` is invalid, for example `"yesterday"`, an unquoted date or an unknown field in the table, now fails to load with a `ValueError` instead of the key being ignored. Quote dates, e.g. `exclude-newer = "2026-10-12"`, in [#3024](https://github.com/conda/rattler/pull/3024)

### Fixed

- `solve()` warns about identical duplicate records and keeps the first one instead of failing; duplicates whose metadata differs still raise, in [#3043](https://github.com/conda/rattler/pull/3043)
- `Gateway.query()` on a sharded channel returns only the requested package from a shard. Alias shards on `conda-pypi` made `solve()` fail with `encountered duplicate records`, in [#3059](https://github.com/conda/rattler/pull/3059)
- Version specs pad missing components with zeros on both sides, so `1.1c.1.*` matches `1.1c0.1` and `~=1.1c.1.1` matches `1.1c0.1.2`, in [#2965](https://github.com/conda/rattler/pull/2965)
- `VirtualPackage.detect()` finds `__glibc` on Linux systems without `ldd`, through `getconf GNU_LIBC_VERSION` or the glibc loader, in [#3105](https://github.com/conda/rattler/pull/3105)
- `install()` never records `sha256_in_prefix` for softlinks, so `conda-meta/*.json` no longer depends on which link method won a race on macOS, in [#2983](https://github.com/conda/rattler/pull/2983)
- `PathsJson.from_deprecated_package_directory()` returns its entries sorted by path in [#2996](https://github.com/conda/rattler/pull/2996)
- Type `PackageRecord(features=...)` as `str`, like the `features` property; a list was never accepted, in [#3127](https://github.com/conda/rattler/pull/3127)

### Performance

- Speed up `solve()` and `solve_with_sparse_repodata()` by updating resolvo to 0.12.2 ([prefix-dev/resolvo#307](https://github.com/prefix-dev/resolvo/pull/307)) in [#2993](https://github.com/conda/rattler/pull/2993)
- Test a version spec once per version instead of once per build in `solve()` and `solve_with_sparse_repodata()` in [#2947](https://github.com/conda/rattler/pull/2947)
- Read package archives in bulk in `index_fs()` and `index_s3()` in [#3089](https://github.com/conda/rattler/pull/3089)

### Security

- Update `zip` to 9.1.3 (also shipped in 0.28.1) in [#3035](https://github.com/conda/rattler/pull/3035)
- Verify every shard of a sharded channel against the hash in its shard index before parsing or caching it. The shard cache is shared between channels, so one channel could serve a shard under another channel's hash and poison it, in [#3060](https://github.com/conda/rattler/pull/3060)
- Record the sha256 of the downloaded archive in the package cache instead of the expected one, reject local archives whose sha256 doesn't match the record, and don't reuse a cached entry without a recorded sha256 for a record that has one, in [#2959](https://github.com/conda/rattler/pull/2959)

## [0.28.1] - 2026-10-29

This patch release is built from 0.28.0 and changes only the bundled `zip` crate. Nothing changes in the Python API.

### Security

- Update `zip` to 9.1.3, which is used to read `.conda` archives during `install()` and extraction. It fixes archives that list different contents than other ZIP readers would see ([GHSA-m665-v7pm-7grj](https://github.com/zip-rs/zip2/security/advisories/GHSA-m665-v7pm-7grj) / CVE-2026-115905, [GHSA-wjr6-mhvj-cjvm](https://github.com/zip-rs/zip2/security/advisories/GHSA-wjr6-mhvj-cjvm)) and stream validation that accepted a missing footer and shifted offsets ([GHSA-gmfj-vffv-32pw](https://github.com/zip-rs/zip2/security/advisories/GHSA-gmfj-vffv-32pw)), backported from [#3035](https://github.com/conda/rattler/pull/3035)

## [0.28.0] - 2026-10-23

### Highlights

**Security fixes in the bundled TLS stack.** The wheels now ship `rustls-webpki` 0.103.16 and `webpki-root-certs` 1.0.11, which stop trusting the compromised eMudhra/emSign intermediates ([RUSTSEC-2026-0382](https://rustsec.org/advisories/RUSTSEC-2026-0382.html), [RUSTSEC-2026-0383](https://rustsec.org/advisories/RUSTSEC-2026-0383.html)), plus `rustls` 0.23.46 and `quinn-proto` 0.11.19 for the advisories listed under Security below. Nothing changes in the Python API; upgrading is enough.

**Breaking: build strings are `BuildString` objects.** `PackageRecord.build`, `IndexJson.build` and friends return a `BuildString` instead of a `str`, and the constructors and setters that take a build string (`PackageRecord(...)`, `record.build = ...`, `GenericVirtualPackage(...)`) only accept a `BuildString`. New values are validated against CEP 26, while build strings read from existing metadata are not. Watch out for comparisons: `record.build == "py312_0"` used to be a plain string comparison and is now always `False` without raising an error, so convert explicitly.

```python
str(record.build).startswith("py312")             # read the text
record.build = BuildString("py312_1")             # validated against CEP 26
record.build = BuildString.new_unchecked("py3-none-any")  # keep a non-conforming value
GenericVirtualPackage(PackageName("__archspec"), Version("1"), BuildString("x86_64"))
```

**Breaking: `exclude_newer` also applies to locked and pinned packages.** Until now `solve(..., exclude_newer=...)` only filtered records coming from the channels, so a record passed through `locked_packages` or `pinned_packages` slipped past the cutoff. Now a locked record newer than the cutoff is no longer preferred and the solver falls back to an older one, and a pinned record newer than the cutoff makes the solve fail with an error that names the cutoff. If you re-solve an existing lock file with a tighter cutoff, expect older packages or a `SolverError` where you previously got the locked ones.

**Layered package caches.** `PackageCache` and `PackageCacheLayer` describe a package cache made of several directories, for example a writable cache of your own in front of a shared read-only one, each with its own validation mode and include/exclude filters. Pass it to `install()` through the new `package_cache` argument.

```python
cache = PackageCache.from_layers([
    PackageCacheLayer("/home/me/.cache/my-tool/pkgs"),
    PackageCacheLayer("/opt/shared/pkgs").with_validation_mode(ValidationMode.fast()).excluding(MatchSpec("openssl")),
])
await install(records, target_prefix, package_cache=cache)
```

**Faster solves.** Candidate versions are ranked once per package instead of compared over and over while sorting, which cut solve times by 8.9% (geometric mean) across the benchmark environments and by 12% to 14% for the larger ones like TensorFlow and Quetz.

### Added

- `PackageCache`, `PackageCacheLayer`, `CacheIndex` and `ValidationMode`, and a `package_cache` argument for `install()` that takes precedence over `cache_dir`, in [#2915](https://github.com/conda/rattler/pull/2915) and [#2933](https://github.com/conda/rattler/pull/2933)
- `BuildString`, with `BuildString.new_unchecked()` for values that don't conform to CEP 26, in [#2430](https://github.com/conda/rattler/pull/2430)
- `DetectionOutcome.diagnostics`, the non-empty stderr of detectors that succeeded, so a report that a client rejects can still be explained, in [#2913](https://github.com/conda/rattler/pull/2913)

### Changed

- **BREAKING:** `PackageRecord.build`, `IndexJson.build` and the other build string properties return a `BuildString` instead of a `str`, and `PackageRecord(...)`, the `build` setters and `GenericVirtualPackage(...)` raise `TypeError` when given a `str`, in [#2430](https://github.com/conda/rattler/pull/2430)
- **BREAKING:** `solve()` applies `exclude_newer` to `locked_packages` (no longer preferred when too new) and `pinned_packages` (the solve fails when one is too new) instead of only to records from the channels, in [#2940](https://github.com/conda/rattler/pull/2940)
- `index_fs()`/`index_s3()` put packages that have `flags` into the legacy `packages`/`packages.conda` maps instead of the v3 map; v3-only match spec syntax or an explicit `repodata_revision: 3` still places a package in v3, in [#2946](https://github.com/conda/rattler/pull/2946)
- `oci://` channels read the sharded repodata that conda-oci-mirror now publishes instead of downloading the full `repodata.json`, in [#2855](https://github.com/conda/rattler/pull/2855)

### Fixed

- Activation works again on macOS 12.2 and older, where `/usr/bin/env -0` is not available, in [#2866](https://github.com/conda/rattler/pull/2866)
- Keep the code signing identifier and requirements of macOS binaries that `install()` re-signs after prefix replacement, matching what rattler-build does, in [#2930](https://github.com/conda/rattler/pull/2930)
- Run the detectors of virtual packages that are only referenced by optional dependencies (`extra_depends`) in [#2912](https://github.com/conda/rattler/pull/2912)

### Security

- Update `rustls-webpki` to 0.103.16 and `webpki-root-certs` to 1.0.11 to stop trusting the compromised eMudhra/emSign intermediates ([RUSTSEC-2026-0382](https://rustsec.org/advisories/RUSTSEC-2026-0382.html), [RUSTSEC-2026-0383](https://rustsec.org/advisories/RUSTSEC-2026-0383.html)) in [#2977](https://github.com/conda/rattler/pull/2977)
- Update `rustls` to 0.23.46 ([RUSTSEC-2026-0346](https://rustsec.org/advisories/RUSTSEC-2026-0346.html), [RUSTSEC-2026-0347](https://rustsec.org/advisories/RUSTSEC-2026-0347.html), [RUSTSEC-2026-0348](https://rustsec.org/advisories/RUSTSEC-2026-0348.html), [RUSTSEC-2026-0349](https://rustsec.org/advisories/RUSTSEC-2026-0349.html)), `quinn-proto` to 0.11.19 ([RUSTSEC-2026-0338](https://rustsec.org/advisories/RUSTSEC-2026-0338.html), [RUSTSEC-2026-0340](https://rustsec.org/advisories/RUSTSEC-2026-0340.html), [RUSTSEC-2026-0343](https://rustsec.org/advisories/RUSTSEC-2026-0343.html)), `ctutils` to 0.4.5 ([RUSTSEC-2026-0385](https://rustsec.org/advisories/RUSTSEC-2026-0385.html)) and `lru` to 0.18.5 ([RUSTSEC-2026-0253](https://rustsec.org/advisories/RUSTSEC-2026-0253.html)) in [#2977](https://github.com/conda/rattler/pull/2977)
- Update the Sigstore crates to 0.15.1, which embed refreshed Sigstore TUF trust roots for `verify_attestation()` in [#2977](https://github.com/conda/rattler/pull/2977)

### Performance

- Rank candidate versions once per package while solving, 8.9% faster solves (geometric mean) and up to 13.9% on the largest benchmark environment, in [#2948](https://github.com/conda/rattler/pull/2948)
- Cache dependency scores while sorting tied candidates, about 48% less time in the PyTorch candidate-sorting benchmark, in [#2923](https://github.com/conda/rattler/pull/2923)
- Match simple glob patterns in match specs (like `py312*` or `*_cuda`) with prefix/suffix checks instead of the general glob matcher in [#2924](https://github.com/conda/rattler/pull/2924)

## [0.27.1] - 2026-10-05

### Highlights

**Multichannels.** `MultiSource` groups several sources under one name, like conda's `defaults` (`pkgs/main`, `pkgs/r`, `pkgs/msys2`) or its `custom_multichannels`. Pass it to `solve()`, `solve_with_sparse_repodata()` or the `Gateway` methods anywhere a channel goes. The sources of a group share one channel priority tier, the way conda-libmamba-solver treats them: with strict priority a package in an earlier member no longer hides a newer build in a later one, while channels outside the group are still excluded. Within the group, member order only breaks ties. A spec like `defaults::python` matches packages from any member. Members can be channels, channel names, `SparseRepoData` or a custom `RepoDataSource`, but not another `MultiSource`.

```python
defaults = MultiSource("defaults", ["https://repo.anaconda.com/pkgs/main", "https://repo.anaconda.com/pkgs/r"])
records = await solve(
    [defaults],
    ["python 3.12.*"],
    platforms=["linux-64", "noarch"],
    channel_priority=ChannelPriority.Strict,
    virtual_packages=VirtualPackage.detect(),
)
```

`RepoDataRecord.channel` is still the URL of the member the record came from. Solves that don't use a `MultiSource` come out exactly as before.

**Channel-provided virtual package detectors.** Channels can now register detector packages that report virtual packages rattler doesn't know about natively. `Gateway.virtual_package_detectors()` collects the registrations of a set of channels, and `detect_virtual_packages()` installs and runs the accepted detectors behind a consent callback, returning detected values, failures and skipped registrations. `Gateway.query()` can collect registrations for a solve as well, through its new `detector_target` and `constraints` arguments.

### Added

- `MultiSource`, a named group of sources that share a channel priority tier, accepted by `solve()`, `solve_with_sparse_repodata()`, `Gateway.query()`, `Gateway.who_needs()` and `Gateway.names()`, in [#2881](https://github.com/conda/rattler/pull/2881), [#2882](https://github.com/conda/rattler/pull/2882) and [#2884](https://github.com/conda/rattler/pull/2884)
- Discover and run channel-provided virtual package detectors with `Gateway.virtual_package_detectors()`, `detect_virtual_packages()` and the `detector_target`/`constraints` arguments of `Gateway.query()`, along with `DetectorRegistrations`, `ConsentRequest`, `DetectionOutcome` and related types, in [#2864](https://github.com/conda/rattler/pull/2864)
- `PrefixPlaceholder.experimental_offsets` and `PrefixPlaceholder.experimental_shebang_length`, the recorded placeholder offsets from `paths.json`, in [#2565](https://github.com/conda/rattler/pull/2565)
- `freebsd-ppc64` and `freebsd-ppc64le` subdirs in [#2768](https://github.com/conda/rattler/pull/2768)
- `index_fs()`/`index_s3()` accept a v3 revision message in `index-config` and patches can set `extra_depends` and `flags` in [#2668](https://github.com/conda/rattler/pull/2668)

### Fixed

- Parse `::numpy` (an empty channel) as a spec without a channel instead of pinning it to `conda.anaconda.org`, so `MatchSpec("::numpy").channel` is `None` in [#2737](https://github.com/conda/rattler/pull/2737)
- `index_fs()`/`index_s3()` write `repodata_version: 2` only when a `base_url` is set, always write the `v3` map, use `indexed_timestamp` for revision bounds, and validate patches for every subdir before writing anything in [#2668](https://github.com/conda/rattler/pull/2668)
- Keep backslashes in file names when writing `paths.json` and `conda-meta` records on Linux and macOS instead of turning them into path separators, which made such packages fail to install in [#2878](https://github.com/conda/rattler/pull/2878)
- Store the refreshed cache policy after a `304 Not Modified` on the sharded repodata index, so later processes stop revalidating an unchanged index in [#2724](https://github.com/conda/rattler/pull/2724)

## [0.27.0] - 2026-09-29

### Highlights

**Verify Sigstore attestations before installing a package.** `verify_attestation()` checks the Sigstore attestation a channel advertises for a `RepoDataRecord` against a `VerificationPolicy`, and `install()` accepts the same policy to check every package it installs, replaces or relinks before touching the prefix.

```python
from rattler import Issuer, Publisher, VerificationPolicy, install

publisher = Publisher(identity="https://github.com/conda/rattler/*", issuer=Issuer.github_actions())
policy = VerificationPolicy.require(publisher)
await install(records, target_prefix, attestation_policy=policy)
```

A verified attestation also says where the package came from. `VerifiedAttestation.claims` carries what the signing certificate recorded about the CI workload that signed it: repository, commit, ref, workflow, trigger, runner and deployment environment.

```python
outcome = await verify_attestation(record, policy)
if outcome.attestation is not None and outcome.attestation.claims is not None:
    claims = outcome.attestation.claims
    print(claims.source_repository_uri, claims.source_repository_digest, claims.build_config_uri)
```

**Breaking: `S3Config`'s `force_path_style` is `addressing_style` now.** The boolean flag is gone in favor of an explicit `"path"` or `"virtual-host"` string, on both the Python constructor and the `[s3-options.<bucket>]` TOML `Config` reads. A `force-path-style` key left over in an existing config is not rejected: it is silently ignored, and the bucket falls back to virtual-host addressing, so double-check any config using RustFS or another path-style-only S3 endpoint.

```python
from rattler.networking.middleware import S3Config

# before
S3Config(endpoint_url="https://s3.example.com", region="us-east-1", force_path_style=True)
# now
S3Config(endpoint_url="https://s3.example.com", region="us-east-1", addressing_style="path")
```

```toml
# before
[s3-options.my-bucket]
force-path-style = true
# now
[s3-options.my-bucket]
addressing-style = "path"
```

**`Platform` is `Subdir` now.** `Platform`, `PlatformLiteral` and `ParsePlatformError` remain as deprecated aliases that emit a `DeprecationWarning`; switch to `Subdir`, `SubdirLiteral` and `ParseSubdirError`. Parsing behavior is unchanged: an unrecognized name already raised before this rename, and still does.

**Breaking: `Subdir.current()`/`Arch.current()` can raise now.** The `unknown` platform is gone, along with `Platform.unknown` and `only_platform`/`arch` returning `None` for it; `Subdir.all()`/`Platform.all()` yield 32 members instead of 33. On a host with no conda subdir (some WASM targets, Mac Catalyst), `Subdir.current()` and `Arch.current()` raise `RuntimeError("the current host is not a known conda platform")` instead of returning that sentinel.

### Added

- Verify Sigstore attestations with `verify_attestation()`, `VerificationPolicy`, `Publisher` and `Issuer`, and check them during `install()` with the new `attestation_policy` argument in [#2814](https://github.com/conda/rattler/pull/2814)
- Verify against a pinned trust anchor with `TrustedRoot`, avoiding the TUF fetch of the production Sigstore root in [#2834](https://github.com/conda/rattler/pull/2834)
- Read the provenance of a verified package from `VerifiedAttestation.claims`, the Fulcio CI claims of the signing certificate, together with `signed_at`, `log_index`, `log_origin` and `checks`, which records which parts of the Sigstore verification were performed in [#2844](https://github.com/conda/rattler/pull/2844)
- `TrustedRoot.embedded()`, the public good instance's trust anchors that ship with py-rattler, so verification works when `tuf-repo-cdn.sigstore.dev` is unreachable in [#2844](https://github.com/conda/rattler/pull/2844)
- `PackageRecord.attestations_sha256`, the sha256 of a package's Sigstore attestation sidecar, in [#2773](https://github.com/conda/rattler/pull/2773)
- `PackageRecord.indexed_timestamp`, the server-assigned time an artifact first entered the channel index, in [#2790](https://github.com/conda/rattler/pull/2790)
- `timestamp_policy` on `solve()`/`solve_with_sparse_repodata()`, controlling whether `exclude_newer` filtering prefers `indexed_timestamp`, falls back to the build `timestamp`, or requires one of them explicitly, in [#2798](https://github.com/conda/rattler/pull/2798)
- `FileMode.mode`, returning `"binary"`, `"text"` or `"unknown"` in [#2789](https://github.com/conda/rattler/pull/2789)
- `__amdgpu` and `__amdgpu_arch` virtual package overrides in [#2806](https://github.com/conda/rattler/pull/2806)

### Changed

- **BREAKING:** `S3Config` takes `addressing_style` (`"path"` or `"virtual-host"`) instead of `force_path_style: bool`; `Config.s3_options` and its underlying TOML follow the same rename in [#2843](https://github.com/conda/rattler/pull/2843)
- **BREAKING:** `Subdir.current()`/`Arch.current()` raise `RuntimeError` instead of returning the now-removed `unknown` platform in [#2786](https://github.com/conda/rattler/pull/2786)
- Rename `Platform` to `Subdir` and validate names against CEP 26; `Platform`, `PlatformLiteral` and `ParsePlatformError` remain as deprecated aliases, and parsing an unrecognized name still raises the way it always did in [#2787](https://github.com/conda/rattler/pull/2787)

### Fixed

- Resolve packages reachable only through a dependency's `extra_depends` when solving from `SparseRepoData`, so extras work with the sources `solve()` gained in 0.26.0 in [#2830](https://github.com/conda/rattler/pull/2830)
- Refresh expiring S3 credentials during a long-running `index_s3()` instead of resolving them once, so temporary credentials from SSO, an assumed role or instance metadata no longer expire mid-run in [#2846](https://github.com/conda/rattler/pull/2846) and [#2847](https://github.com/conda/rattler/pull/2847)
- Fall back to `repodata.json` instead of erroring when an OCI channel doesn't support sharded repodata in [#2733](https://github.com/conda/rattler/pull/2733)
- Stop writing a `v0` entry into `repodata_revisions` for channels indexed with `index_fs`/`index_s3` that only hold legacy-layout packages in [#2785](https://github.com/conda/rattler/pull/2785)
- Stop excluding a package from legacy repodata written by `index_fs`/`index_s3` just because one of its extras requires the v3 layout in [#2809](https://github.com/conda/rattler/pull/2809)
- Replace a file `install()` can't overwrite in place, such as one owned by another user in a shared prefix, instead of failing in [#2827](https://github.com/conda/rattler/pull/2827)
- Extract packages that carry a directory past Windows' `MAX_PATH` instead of rejecting their entries with `trying to unpack outside of destination path`, which broke `install()` for a deep directory under a short prefix in [#2857](https://github.com/conda/rattler/pull/2857)

## [0.26.0] - 2026-09-10

### Highlights

**Solving got about twice as fast.** Median solve times of `py-rattler-v0.25.0` (resolvo 0.10.3) against this release (0.12.1):

| Environment | 0.25.0 / 0.10.3 | 0.26.0 / 0.12.1 | Reduction |
|---|---:|---:|---:|
| Python 3.9 | 2.948 ms | 1.588 ms | 46.1% |
| xtensor/xsimd | 1.903 ms | 1.163 ms | 38.9% |
| TensorFlow | 152.068 ms | 65.047 ms | 57.2% |
| Quetz | 203.054 ms | 97.023 ms | 52.2% |
| TensorBoard/grpc | 74.354 ms | 30.696 ms | 58.7% |

**Read a single file out of a package without downloading it.** `PackageArchive` opens a `.conda` archive over HTTP range requests and reads only the entries you ask for, so inspecting metadata no longer costs a full download. Local paths work too, and `RepoDataRecord.from_package_archive()` turns a local `.conda` or `.tar.bz2` into a record that `install()` accepts.

```python
from rattler.package_streaming import PackageArchive

pkg = await PackageArchive.from_url(client, url)
index = await pkg.index_json()
recipe = await pkg.read_file("info/recipe/meta.yaml")
```

**Solve from repodata you already have.** `solve` accepts `SparseRepoData` next to channels and `RepoDataSource`, so cached or locally produced repodata can go into a solve without routing it through the gateway. Both solve entry points also gained `add_pip_as_python_dependency`.

```python
sparse = SparseRepoData(Channel("conda-forge"), "noarch", "noarch/repodata.json")
records = await solve([sparse], ["python 3.12.*"], add_pip_as_python_dependency=True)
```

**Read a config file from Python.** `Config` parses the same TOML the rest of the rattler tooling reads, and `install()`, `index_fs()`, `index_s3()`, `Client.from_config()` and `Gateway.from_config()` accept one. Nothing reads a config file unless you pass it in.

```python
config = Config.load_from_default_locations("rattler-build")
gateway = Gateway.from_config(config)
await install(records, target_prefix, config=config)
```

**Ask what depends on a package.** `Gateway.who_needs()` scans a subdir's repodata in reverse and returns the records that declare a dependency on your target, direct dependents only.

```python
dependents = await Gateway().who_needs([Channel("conda-forge")], ["linux-64"], "openssl")
{d.record.name.normalized for d in dependents}
```

**CEP-6 channel notices.** Pass `channel_notices=True` to `query`/`names` and read them off the result, or fetch them with `Gateway.channel_notices(...)`.

**Breaking: `repodata_revisions` is a list now.** The `vN`-keyed mapping introduced in 0.25.0 let callers hand-write revision statistics that the indexer already derives. Revisions are selected by name now, optionally with a publisher message, and the old mapping raises a `TypeError` that spells out the new shape.

```python
# before
await index_fs(channel_dir, repodata_revisions={"v3": {"n_packages": 1}})
# now
await index_fs(channel_dir, repodata_revisions=["v3"])
await index_fs(channel_dir, repodata_revisions=[{"revision": "v3", "message": "v3 packages"}])
```

**Breaking: CEP-42 relations are followed by default.** `Gateway.query()`, `Gateway.names()` and `solve()` follow a channel's declared `channel_relations` now, pulling the related channels into the query and into the priority order; previously they were ignored. Only channels that publish CEP-42 metadata are affected. Cycles and failed fetches surface as `rattler.exceptions.GatewayWarning`, and `channel_relations="disabled"` restores the old behavior ([#2462](https://github.com/conda/rattler/pull/2462)).

### Added

- Read rattler configuration files from Python with `Config`, including `from_toml`, `load_from_files`, `load_from_default_locations`, `set`/`unset`, `to_toml` and `save` in [#2772](https://github.com/conda/rattler/pull/2772)
- Accept a `config` argument on `install`, `index_fs` and `index_s3`, add `Client.from_config()` and `Gateway.from_config()`, and raise `ConfigError` for a config that cannot be loaded in [#2772](https://github.com/conda/rattler/pull/2772)
- Look up reverse dependencies with `Gateway.who_needs(sources, platforms, target)`, returning `Dependent` edges with `record`, `dependency`, `kind`, `run_export_kind` and `extra` in [#2738](https://github.com/conda/rattler/pull/2738)
- Inspect the packages a channel marks as removed through `GatewayQueryResult.removed`, `SparseRepoData.load_removed()` and the new `RemovedPackage` in [#2751](https://github.com/conda/rattler/pull/2751)
- Expose `noarch`, `extra_depends`, `flags`, `purls`, `python_site_packages_path` and `repodata_revision` on `IndexJson` in [#2771](https://github.com/conda/rattler/pull/2771)
- Build a `RepoDataRecord` from a local `.conda` or `.tar.bz2` archive with `await RepoDataRecord.from_package_archive(path)`, ready to pass to `install()`, in [#2698](https://github.com/conda/rattler/pull/2698)
- Add stable `MatchSpec.to_canonical_string()` output and `CanonicalMatchSpecError` for values the grammar cannot represent in [#2670](https://github.com/conda/rattler/pull/2670)
- Expose repodata revision metadata on `RepoData`, `ChannelInfo` and `SparseRepoData`, plus `PackageRecord.flags`, in [#2674](https://github.com/conda/rattler/pull/2674)
- Add the `networkx` install extra for `PackageRecord.to_graph()` in [#2725](https://github.com/conda/rattler/pull/2725)
- Publish wheels for Windows ARM64 and Linux RISC-V GNU and musl in [#2700](https://github.com/conda/rattler/pull/2700)
- `PackageArchive` for sparse reads from remote and local packages, with `read_file`, `read_files`, `list_files`, `index_json` and `paths_json` in [#2632](https://github.com/conda/rattler/pull/2632)
- Accept `SparseRepoData` directly as a `solve` source in [#2627](https://github.com/conda/rattler/pull/2627)
- `add_pip_as_python_dependency` on `solve` and `solve_with_sparse_repodata` in [#2677](https://github.com/conda/rattler/pull/2677)
- CEP-6 channel notices: `Gateway.channel_notices()` plus a `channel_notices` flag on `query` and `names` in [#2639](https://github.com/conda/rattler/pull/2639)
- `ChannelPriority.Flexible` in [#2617](https://github.com/conda/rattler/pull/2617)
- `alternative_target_prefix` on `Installer`, to patch a different prefix into hardcoded paths in [#2484](https://github.com/conda/rattler/pull/2484)
- iOS and Android subdirs with matching `__ios` and `__android` virtual packages and overrides in [#2613](https://github.com/conda/rattler/pull/2613)
- `emscripten-wasm64` platform in [#2680](https://github.com/conda/rattler/pull/2680)
- `cache_dir` on `VirtualPackage.detect()` in [#2568](https://github.com/conda/rattler/pull/2568)
- Signed entry-point launchers for Windows x86, x64 and arm64 in [#2493](https://github.com/conda/rattler/pull/2493)

### Changed

- **BREAKING:** `index_fs`/`index_s3` take `repodata_revisions` as a sequence of selections (`["v3"]` or `[{"revision": "v3", "message": ...}]`); the `vN`-keyed mapping and `RepodataRevisionMetadata` are gone in [#2669](https://github.com/conda/rattler/pull/2669)
- **BREAKING:** `Gateway.query()`, `Gateway.names()` and `solve()` follow CEP-42 `channel_relations` by default, so channels declaring relations contribute extra channels to the query and the priority order; the new `channel_relations` and `channel_relations_max_depth` arguments control it, and `"disabled"` restores the old behavior in [#2462](https://github.com/conda/rattler/pull/2462)
- Run `Gateway.who_needs()` against full repodata instead of fetching one shard per package name, and take `SourceConfig.sharded_enabled` literally: `file://` channels are never sharded, and `fast.prefix.dev` no longer forces sharding on in [#2776](https://github.com/conda/rattler/pull/2776)
- Upgrade PyO3 to 0.29 in [#2545](https://github.com/conda/rattler/pull/2545) and [#2546](https://github.com/conda/rattler/pull/2546)
- Bound concurrent downloads with a semaphore in [#2475](https://github.com/conda/rattler/pull/2475)
- Record git `lfs` on source locations in the lock file in [#2633](https://github.com/conda/rattler/pull/2633)

### Fixed

- Make `MatchSpec` parsing and `str(MatchSpec)` round-trip safely in awkward cases; build-only specs now render as `foo[build="py39h123_0"]` instead of inventing a `*` version in [#2670](https://github.com/conda/rattler/pull/2670)
- Canonicalize `depends`, `constrains` and `extra_depends` when `index_fs`/`index_s3` write v3 repodata in [#2718](https://github.com/conda/rattler/pull/2718)
- Keep packages with legacy-compatible `extra_depends` in legacy repodata so older clients can see them in [#2721](https://github.com/conda/rattler/pull/2721)
- Leave archives listed under the `removed` key of a `repodata.json` out of `Gateway.query()`, `Gateway.names()` and `SparseRepoData.load_records()` results, matching sharded channels; they are not installable and were never valid solve candidates in [#2751](https://github.com/conda/rattler/pull/2751)
- Deduplicate archives present in both legacy and v3 repodata and prefer the v3 record in [#2720](https://github.com/conda/rattler/pull/2720)
- Rate a solvable's repeated requirements on the same package by the most restrictive one, so `solve()` picks the same build for tied candidates across platforms in [#2649](https://github.com/conda/rattler/pull/2649)
- Fix a panic in the solver's conflict detection that could abort a `solve()` ([resolvo#231](https://github.com/prefix-dev/resolvo/pull/231))
- Accept quoted extras lists in `MatchSpec` (`foobar[extras=["science"]]`) and enforce CEP 44's group-name grammar in [#2552](https://github.com/conda/rattler/pull/2552)
- Keep a trailing underscore in a `MatchSpec` version instead of splitting it into the build string, per CEP 33: `tmux=3.7b_` is version `3.7b_` with no build in [#2606](https://github.com/conda/rattler/pull/2606)
- Follow the OCI registry's `WWW-Authenticate` challenge in [#2628](https://github.com/conda/rattler/pull/2628)
- Report a missing OCI manifest as a 404 in [#2651](https://github.com/conda/rattler/pull/2651) and retry a digest-addressed blob 404 through the manifest in [#2653](https://github.com/conda/rattler/pull/2653)
- Honor `max-age` without a `public` cache directive in [#2664](https://github.com/conda/rattler/pull/2664)
- Limit concurrent shard cache reads in the gateway in [#2163](https://github.com/conda/rattler/pull/2163)
- Detect read-only filesystems in the package cache instead of failing in [#2594](https://github.com/conda/rattler/pull/2594)
- Reject a truncated package archive in `extract()` and `download_and_extract()` instead of leaving an empty directory behind, and skip tar symlink entries on Windows rather than failing the whole extraction in [#2748](https://github.com/conda/rattler/pull/2748)
- Make the Windows package-cache rename retry actually fire in [#2555](https://github.com/conda/rattler/pull/2555)
- Include the sha256 in the cache key for `file://` packages in [#2507](https://github.com/conda/rattler/pull/2507)
- Use a valid regex when searching Windows keyring credentials in [#2564](https://github.com/conda/rattler/pull/2564)
- Write `repodata.json` atomically when indexing in [#2511](https://github.com/conda/rattler/pull/2511)
- Make shard creation deterministic in [#2553](https://github.com/conda/rattler/pull/2553)
- Preserve a leading `..` when normalizing `UrlOrPath`, so distinct relative paths no longer collapse in [#2548](https://github.com/conda/rattler/pull/2548)
- Escape environment variable values in activation scripts in [#2621](https://github.com/conda/rattler/pull/2621) and preserve newlines in them in [#2591](https://github.com/conda/rattler/pull/2591)
- Build the pty support on Android, OpenBSD and illumos in [#2533](https://github.com/conda/rattler/pull/2533), [#2524](https://github.com/conda/rattler/pull/2524) and [#2635](https://github.com/conda/rattler/pull/2635)
- Build the sdist with pax tar headers by requiring maturin 1.14 in [#2696](https://github.com/conda/rattler/pull/2696)

### Performance

- Cut solve times by 38.9% to 58.7% (51.2% geometric mean) from py-rattler 0.25.0 / resolvo 0.10.3 to 0.26.0 / 0.12.1, combining Resolvo's clause and hot-path work with Rattler's candidate-ordering changes in [#2520](https://github.com/conda/rattler/pull/2520), [#2609](https://github.com/conda/rattler/pull/2609), [#2711](https://github.com/conda/rattler/pull/2711) and [#2730](https://github.com/conda/rattler/pull/2730)
- Extract packages on a blocking worker, which speeds up `install()`, `extract()` and `download_and_extract()`, most noticeably on Windows in [#2748](https://github.com/conda/rattler/pull/2748)
- Speed up version, version spec and match spec parsing in [#2515](https://github.com/conda/rattler/pull/2515)
- Speed up CUDA virtual package detection in [#2568](https://github.com/conda/rattler/pull/2568)
- Probe reflink support once per filesystem instead of per file in [#2508](https://github.com/conda/rattler/pull/2508)
- Avoid parsing match specs when checking dependency overrides in [#2506](https://github.com/conda/rattler/pull/2506)

## [0.25.0] - 2026-06-09

### Changed

- **BREAKING:** Rework the `repodata_revisions` indexing API to a `vN`-keyed dictionary and (de)serialize `info.repodata_revisions` as a dictionary. `index_fs`/`index_s3` now take `RepodataRevisions` (e.g. `{"v3": {"n_packages": 1}}`) with `oldest`/`newest` as `datetime`; `RepodataRevisionInfo` is replaced by `RepodataRevisions` and `RepodataRevisionMetadata` in [#2485](https://github.com/conda/rattler/pull/2485)

### Fixed

- Handle missing components when parsing packages: `AboutJson`, `IndexJson`, `PathsJson`, and `RunExportsJson`'s `from_remote_url` now return `None` instead of raising when the component is absent in [#2488](https://github.com/conda/rattler/pull/2488)

## [0.24.0] - 2026-05-20

### Added

- Add additional parameters to `Client` (auth storage, proxy config, cache dir, etc.) in [#2273](https://github.com/conda/rattler/pull/2273)
- Expose `extra_depends` on `PackageRecord` in [#2268](https://github.com/conda/rattler/pull/2268)
- Add support for [CEP-42](https://github.com/conda/ceps/blob/main/cep-0042.md) channel relations in repodata in [#2370](https://github.com/conda/rattler/pull/2370)
- Add repodata revisions as proposed in [conda/ceps#146](https://github.com/conda/ceps/pull/146) in [#2379](https://github.com/conda/rattler/pull/2379)
- Implement simplified variant selection with `flags` in [#2381](https://github.com/conda/rattler/pull/2381)
- Implement shell flavors and workspace-wide initialization in [#2259](https://github.com/conda/rattler/pull/2259)
- Handle HTTP 501 responses in sharded repodata fetching in [#2401](https://github.com/conda/rattler/pull/2401)
- Add `__cuda_arch` virtual package in [#1863](https://github.com/conda/rattler/pull/1863)
- Graduate extras, conditionals, and `flags` from experimental in [#2450](https://github.com/conda/rattler/pull/2450)
- Published wheels now include a CycloneDX SBOM of the Rust dependency tree under `.dist-info/sboms/` ([PEP 770](https://peps.python.org/pep-0770/))

### Changed

- **BREAKING:** Lockfile v7 — restructured format with platform-keyed environments, partial source records, source timestamps, and `run_exports` on source packages ([#2026](https://github.com/conda/rattler/pull/2026), [#2348](https://github.com/conda/rattler/pull/2348))
- **BREAKING:** Move `min_age` into `exclude_newer` and allow per-channel configuration in [#2279](https://github.com/conda/rattler/pull/2279)
- Replace `chrono` with `jiff` for date/time handling in [#1905](https://github.com/conda/rattler/pull/1905)

### Fixed

- Prevent package-cache path traversal via malicious build strings in untrusted channel metadata ([GHSA-h672-p7h7-97v9](https://github.com/conda/rattler/security/advisories/GHSA-h672-p7h7-97v9))
- Reject path traversal in Python entry points ([CVE-2026-47425](https://github.com/conda/rattler/security/advisories/GHSA-q53q-5r4j-5729)) in [#2445](https://github.com/conda/rattler/pull/2445)
- Make sdist PEP 625 conformant and trim bundled test data (roughly halves sdist size) in [#2470](https://github.com/conda/rattler/pull/2470)
- Retry temp-directory rename on transient Windows errors in [#2453](https://github.com/conda/rattler/pull/2453)
- Render conditional `when` dependencies as defined in CEP 43 in [#2436](https://github.com/conda/rattler/pull/2436)
- Avoid runtime import of `typing_extensions` in the index module in [#2428](https://github.com/conda/rattler/pull/2428)
- Make build string matching case-insensitive per CEP-29 in [#2386](https://github.com/conda/rattler/pull/2386)
- Fix ordering of `dev` and `post` components in version comparison in [#2299](https://github.com/conda/rattler/pull/2299)
- Fix `StrictVersion` `Ord` contract violation in [#2225](https://github.com/conda/rattler/pull/2225)
- Sort paths returned by `link_package_sync` for deterministic install output in [#2418](https://github.com/conda/rattler/pull/2418)
- Copy symlinked files when symbolic linking is disabled in [#2409](https://github.com/conda/rattler/pull/2409)
- Handle missing symlinks on Windows install path in [#2399](https://github.com/conda/rattler/pull/2399)
- Don't assume path is a `file://` URL in run-exports extraction in [#2411](https://github.com/conda/rattler/pull/2411)

### Performance

- Bump `resolvo` to 0.10.3, delivering an almost 2x solver speedup ([prefix-dev/resolvo#221](https://github.com/prefix-dev/resolvo/pull/221))
- Preserve `Arc` when crossing the Python custom-source boundary, improving solver performance with many custom sources in [#2400](https://github.com/conda/rattler/pull/2400)

## [0.23.2] - 2026-03-19

### Added

- Expose `WhlPackageRecord` to Python by @Anshgrover23 in [#2221](https://github.com/conda/rattler/pull/2221)
- Add custom progress reporter callbacks to installer by @ritankarsaha in [#2187](https://github.com/conda/rattler/pull/2187)
- Add FreeBSD 32-bit and ARM64 platform support by @wolfv in [#2227](https://github.com/conda/rattler/pull/2227)

### Changed

- Bump dependency versions in [#2237](https://github.com/conda/rattler/pull/2237)
- Improve Windows GUI app launching and file extension registration in [#2135](https://github.com/conda/rattler/pull/2135)

### Fixed

- Handle invalid characters in LibC family for virtual packages in [#2209](https://github.com/conda/rattler/pull/2209)
- Fall back to AWS SDK credential chain for S3 when no rattler credentials are set in [#2222](https://github.com/conda/rattler/pull/2222)
- Fix upload token matching for anaconda.org in [#2231](https://github.com/conda/rattler/pull/2231)
- Preserve mirror URL path when rewriting requests in [#2183](https://github.com/conda/rattler/pull/2183)
- Replace panicking unwrap/expect in mirror, S3, and GCS middleware in [#2216](https://github.com/conda/rattler/pull/2216)
- Keep removed package metadata in repodata in [#2210](https://github.com/conda/rattler/pull/2210)

## [0.23.1] - 2026-03-10

### Added

- Add methods to download a file by @pavelzw in [#2201](https://github.com/conda/rattler/pull/2201)

## [0.23.0] - 2026-03-06

### Added

- Add support for range requests to download individual files from packages ([#1935](https://github.com/conda/rattler/pull/1935), [#2178](https://github.com/conda/rattler/pull/2178))
- Add `timeout` parameter to `Client` ([#2151](https://github.com/conda/rattler/pull/2151))
- Add `default_client` with built-in retry, OCI, GCS, and S3 middleware ([#2106](https://github.com/conda/rattler/pull/2106))
- Expose `archspec` in virtual package overrides ([#2019](https://github.com/conda/rattler/pull/2019))
- Implement comparison and hashing for `PackageRecord` types ([#2046](https://github.com/conda/rattler/pull/2046))
- Support glob and regex patterns in repodata queries ([#2036](https://github.com/conda/rattler/pull/2036))
- Add OAuth/OIDC authentication support in the authentication middleware ([#2049](https://github.com/conda/rattler/pull/2049))
- Add extra to AboutJson ([#2198](https://github.com/conda/rattler/pull/2198))

### Changed

- **BREAKING:** Standardize exception names to `*Error` suffix ([#2083](https://github.com/conda/rattler/pull/2083))
- **BREAKING:** Make `name` in `MatchSpec` non-optional ([#2132](https://github.com/conda/rattler/pull/2132))
- **BREAKING:** Remove support for JLAP; `jlap_enabled` is now deprecated and ignored in `FetchRepoDataOptions` and `SourceConfig` ([#2038](https://github.com/conda/rattler/pull/2038))
- **BREAKING:** Replace `; if` conditional dependency syntax with `when` key (e.g., `foo[when="python >=3.6"]` instead of `foo; if python >=3.6`) to align with the [conda CEP](https://github.com/conda/ceps/pull/111); the old syntax now raises an error ([#2007](https://github.com/conda/rattler/pull/2007))
- **BREAKING:** Restructure experimental repodata to use a `v3` top-level key with per-archive-type sub-maps (`conda`, `tar.bz2`, `whl`), replacing the separate `packages.whl` key, to align with the conda CEPs for [repodata v3](https://github.com/conda/ceps/pull/146), [conditional dependencies](https://github.com/conda/ceps/pull/111), and [wheel support](https://github.com/conda/ceps/pull/145) ([#2093](https://github.com/conda/rattler/pull/2093))
- Use `Arc<RepoDataRecord>` throughout the gateway and Python bindings, eliminating redundant copies when passing records between Python and Rust (e.g., parsing repodata and feeding it to the solver); also release the GIL during `SparseRepoData` construction to allow parallel channel loading ([#2061](https://github.com/conda/rattler/pull/2061))
- Replace `.conda` extraction with fully async `astral-async-zip`, improving package download and extraction performance ([#1855](https://github.com/conda/rattler/pull/1855))

### Fixed

- Fix type error for `channels` argument of `Environment` ([#2062](https://github.com/conda/rattler/pull/2062))
- Cache GCS OAuth2 token across requests ([#2114](https://github.com/conda/rattler/pull/2114))
- Reuse reqwest client in OCI middleware ([#2089](https://github.com/conda/rattler/pull/2089))
- Record actual link type in `PrefixRecord` instead of always writing `HardLink` ([#2169](https://github.com/conda/rattler/pull/2169))
- Fix bz2 cache state being overwritten with zst state in repodata cache ([#2180](https://github.com/conda/rattler/pull/2180))
- Enable deletion of memory-mapped repodata on Windows during concurrent fetches ([#2084](https://github.com/conda/rattler/pull/2084))
- Resolve data race in `BarrierCell` by using `compare_exchange` instead of `fetch_max` ([#2101](https://github.com/conda/rattler/pull/2101))
- Handle cleanup failures during installation without panicking ([#2088](https://github.com/conda/rattler/pull/2088))
- Replace panicking unwraps in `OCIUrl::new` with proper error handling ([#2162](https://github.com/conda/rattler/pull/2162))
- Fix track features package record ordering ([#2092](https://github.com/conda/rattler/pull/2092))
- Retry at least three times during install on broken pipe errors ([#2068](https://github.com/conda/rattler/pull/2068))
- Gracefully handle missing `$HOME` in file backend ([#2065](https://github.com/conda/rattler/pull/2065))
- Tolerate already-deleted conda-meta files during concurrent unlink ([#2060](https://github.com/conda/rattler/pull/2060))
- Cache negative credential lookups in auth middleware, significantly improving performance on hosts without stored credentials ([#2055](https://github.com/conda/rattler/pull/2055))
- Set modification time of patched files to ensure pyc files get updated ([#2096](https://github.com/conda/rattler/pull/2096))

### Performance

- Optimized repodata loading: up to 65x faster for in-memory queries and 2.4x faster for warm disk cache ([#2058](https://github.com/conda/rattler/pull/2058))
- Speed up matchspec parsing by ~2x ([#2066](https://github.com/conda/rattler/pull/2066))

[Unreleased]: https://github.com/conda/rattler/compare/py-rattler-v0.23.1...HEAD
[0.23.0]: https://github.com/conda/rattler/compare/py-rattler-v0.22.0...py-rattler-v0.23.0
[0.23.1]: https://github.com/conda/rattler/compare/py-rattler-v0.23.0...py-rattler-v0.23.1
