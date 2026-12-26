from __future__ import annotations

import datetime
from collections.abc import Sequence
from typing import TYPE_CHECKING, Literal

from rattler.channel.channel import Channel
from rattler.channel.channel_priority import ChannelPriority
from rattler.match_spec.match_spec import MatchSpec
from rattler.platform.subdir import Subdir, SubdirLiteral
from rattler.rattler import PyMatchSpec, py_solve, py_solve_with_sparse_repodata
from rattler.repo_data.gateway import ChannelRelationsMode, Gateway, _convert_sources
from rattler.repo_data.multi_source import MultiSource
from rattler.repo_data.record import RepoDataRecord
from rattler.repo_data.sparse import PackageFormatSelection, SparseRepoData
from rattler.virtual_package.generic import GenericVirtualPackage
from rattler.virtual_package.virtual_package import VirtualPackage

if TYPE_CHECKING:
    from rattler.repo_data.source import RepoDataSource

SolveStrategy = Literal["highest", "lowest", "lowest-direct"]
"""Defines the strategy to use when multiple versions of a package are available during solving."""


TimestampPolicy = Literal["allow-missing", "require-timestamp", "require-indexed-timestamp"]
"""Timestamp selection and missing metadata policy for cutoff filtering."""


async def solve(
    sources: Sequence[Channel | MultiSource | str | RepoDataSource | SparseRepoData],
    specs: Sequence[MatchSpec | str],
    gateway: Gateway | None = None,
    platforms: Sequence[Subdir | SubdirLiteral] | None = None,
    locked_packages: Sequence[RepoDataRecord] | None = None,
    pinned_packages: Sequence[RepoDataRecord] | None = None,
    additional_packages: Sequence[RepoDataRecord] | None = None,
    virtual_packages: Sequence[GenericVirtualPackage | VirtualPackage] | None = None,
    timeout: datetime.timedelta | None = None,
    channel_priority: ChannelPriority = ChannelPriority.Strict,
    exclude_newer: datetime.datetime | datetime.timedelta | None = None,
    strategy: SolveStrategy = "highest",
    constraints: Sequence[MatchSpec | str] | None = None,
    channel_relations: ChannelRelationsMode | None = None,
    channel_relations_max_depth: int | None = None,
    add_pip_as_python_dependency: bool = False,
    timestamp_policy: TimestampPolicy = "require-timestamp",
    package_format_selection: PackageFormatSelection | None = None,
    prefer_flags: Sequence[str] | None = None,
    avoid_flags: Sequence[str] | None = None,
) -> list[RepoDataRecord]:
    """
    Resolve the dependencies and return the `RepoDataRecord`s
    that should be present in the environment.

    Arguments:
        sources: The sources to query for the packages. Can be channels (by name, URL,
                 or Channel object), `MultiSource` groups, custom RepoDataSource implementations or
                 SparseRepoData objects.
        specs: A list of matchspec to solve.
        platforms: The platforms to query for the packages. If `None` the current platform and
                `noarch` is used.
        gateway: The gateway to use for acquiring repodata.
        locked_packages: Records of packages that are previously selected.
                 If the solver encounters multiple variants of a single
                 package (identified by its name), it will sort the records
                 and select the best possible version. However, if there
                 exists a locked version it will prefer that variant instead.
                 This is useful to reduce the number of packages that are
                 updated when installing new packages. Usually you add the
                 currently installed packages or packages from a lock-file here.
        pinned_packages: Records of packages that are previously selected and CANNOT
                 be changed. If the solver encounters multiple variants of
                 a single package (identified by its name), it will sort the
                 records and select the best possible version. However, if
                 there is a variant available in the `pinned_packages` field it
                 will always select that version no matter what even if that
                 means other packages have to be downgraded.
        additional_packages: Records that are candidates in the solve, without any
                 preference. Unlike `locked_packages`, these packages are not
                 favored. And unlike `pinned_packages`, they do not restrict the candidates
                 for their package. Use them for records already installed in a prefix that
                 may come from channels no longer in `available_packages`. Channel priority
                 treats each record as if it came from the highest-priority channel channel
                 in `available_packages` that contains a package with the same name, or from
                 the highest-priority channel when none does. As a result:
                   - with `ChannelPriority.Strict`, strict channel priority never removes
                     these records, and they never cause a channel record to be removed.
                   - with `ChannelPriority.Flexible`, they compete with records from the same channel
                   - with `ChannelPriority.Disabled`, they compete with all records
                   - with `ChannelPriority.VersionFirst`, they compete with all records and
                     rank with that channel when versions tie
                 A record from a lower-priority channel therefore competes with higher-priority
                 channels. For example, an installed `foo 3.0` from a lower-priority channel is selected
                 over `foo 2.0` from a higher-priority channel
        virtual_packages: A list of virtual packages considered active.
        channel_priority: (Default = ChannelPriority.Strict) How the order of the
                 channels affects the solve, see `ChannelPriority` for available modes.
        timeout:    The maximum time the solver is allowed to run.
        exclude_newer: Exclude any record that is newer than the given datetime,
            or newer than the cutoff produced by subtracting a timedelta from now.
            Records exactly at the cutoff are included.
        timestamp_policy: Applies when `exclude_newer` is set. `"require-timestamp"`
            (default) prefers `indexed_timestamp`, falls back to build `timestamp`,
            and rejects records missing both. `"allow-missing"` uses the same
            precedence but includes missing timestamps. `"require-indexed-timestamp"`
            uses only `indexed_timestamp` and rejects records without it.
        strategy: The strategy to use when multiple versions of a package are available.

            * `"highest"`: Select the highest compatible version of all packages.
            * `"lowest"`: Select the lowest compatible version of all packages.
            * `"lowest-direct"`: Select the lowest compatible version for all
              direct dependencies but the highest compatible version of transitive
              dependencies.
        constraints: Additional constraints that should be satisfied by the solver.
            Packages included in the `constraints` are not necessarily installed,
            but they must be satisfied by the solution.
        channel_relations: How to treat CEP-42 ``channel_relations`` metadata while
            acquiring repodata. ``None`` uses the gateway default (``"warn"``), which
            follows relations recursively and reports problems via Python's
            :mod:`warnings` module as :class:`rattler.GatewayWarning`. Pass
            ``"disabled"`` to solve against exactly the given sources, or
            ``"strict"`` to raise on malformed relation metadata.
        channel_relations_max_depth: Maximum recursion depth when following
            ``channel_relations``. ``0`` behaves like ``channel_relations="disabled"``.
        add_pip_as_python_dependency: Add `pip` as a dependency of Python 2 and 3
            package records before solving.
        package_format_selection: Which archive formats of a package are considered when
            the same build is available in more than one format. Applies to every source.
            `None` uses the gateway default (`PackageFormatSelection.PREFER_CONDA`).
        prefer_flags: Flag matchers (for example `"debug"` or `"cuda:*"`) for build
            variants to prefer. When several variants of the same version are
            available, the solver picks one that carries a matching flag, and falls
            back to the others when none does. A higher version always wins.
        avoid_flags: Flag matchers for build variants to avoid. The solver picks a
            variant without a matching flag when one exists, and falls back otherwise.

    Returns:
        Resolved list of `RepoDataRecord`s.
    """
    if gateway is None:
        gateway = Gateway()

    platforms = platforms if platforms is not None else [Subdir.current(), Subdir("noarch")]

    return [
        RepoDataRecord._from_py_record(solved_package)
        for solved_package in await py_solve(
            sources=_convert_sources(sources),
            platforms=[
                platform._inner if isinstance(platform, Subdir) else Subdir(platform)._inner for platform in platforms
            ],
            specs=[
                spec._match_spec if isinstance(spec, MatchSpec) else PyMatchSpec(str(spec), True, True)
                for spec in specs
            ],
            gateway=gateway._gateway,
            locked_packages=[package._record for package in locked_packages or []],
            pinned_packages=[package._record for package in pinned_packages or []],
            additional_packages=[package._record for package in additional_packages or []],
            virtual_packages=[
                v_package.into_generic()._generic_virtual_package
                if isinstance(v_package, VirtualPackage)
                else v_package._generic_virtual_package
                for v_package in virtual_packages or []
            ],
            channel_priority=channel_priority.value,
            timeout=int(timeout / datetime.timedelta(microseconds=1)) if timeout else None,
            exclude_newer_timestamp_ms=int(exclude_newer.replace(tzinfo=datetime.timezone.utc).timestamp() * 1000)
            if isinstance(exclude_newer, datetime.datetime)
            else None,
            exclude_newer_duration_seconds=int(exclude_newer.total_seconds())
            if isinstance(exclude_newer, datetime.timedelta)
            else None,
            strategy=strategy,
            timestamp_policy=timestamp_policy,
            constraints=[
                constraint._match_spec
                if isinstance(constraint, MatchSpec)
                else PyMatchSpec(str(constraint), True, True)
                for constraint in constraints
            ]
            if constraints is not None
            else [],
            channel_relations=channel_relations,
            channel_relations_max_depth=channel_relations_max_depth,
            add_pip_as_python_dependency=add_pip_as_python_dependency,
            package_format_selection=package_format_selection.value if package_format_selection is not None else None,
            prefer_flags=list(prefer_flags) if prefer_flags is not None else None,
            avoid_flags=list(avoid_flags) if avoid_flags is not None else None,
        )
    ]


async def solve_with_sparse_repodata(
    specs: Sequence[MatchSpec | str],
    sparse_repodata: Sequence[SparseRepoData | MultiSource],
    locked_packages: Sequence[RepoDataRecord] | None = None,
    pinned_packages: Sequence[RepoDataRecord] | None = None,
    additional_packages: Sequence[RepoDataRecord] | None = None,
    virtual_packages: Sequence[GenericVirtualPackage | VirtualPackage] | None = None,
    timeout: datetime.timedelta | None = None,
    channel_priority: ChannelPriority = ChannelPriority.Strict,
    exclude_newer: datetime.datetime | datetime.timedelta | None = None,
    strategy: SolveStrategy = "highest",
    constraints: Sequence[MatchSpec | str] | None = None,
    package_format_selection: PackageFormatSelection = PackageFormatSelection.PREFER_CONDA,
    add_pip_as_python_dependency: bool = False,
    timestamp_policy: TimestampPolicy = "require-timestamp",
    prefer_flags: Sequence[str] | None = None,
    avoid_flags: Sequence[str] | None = None,
) -> list[RepoDataRecord]:
    """
    Resolve the dependencies and return the `RepoDataRecord`s
    that should be present in the environment.

    This function is similar to `solve` but instead of querying for repodata
    with a `Gateway` object this function allows you to manually pass in the
    repodata.

    Arguments:
        specs: A list of matchspec to solve.
        sparse_repodata: The repodata to query for the packages. A `MultiSource` of
            `SparseRepoData` makes its repodata share a single channel priority tier.
        locked_packages: Records of packages that are previously selected.
                 If the solver encounters multiple variants of a single
                 package (identified by its name), it will sort the records
                 and select the best possible version. However, if there
                 exists a locked version it will prefer that variant instead.
                 This is useful to reduce the number of packages that are
                 updated when installing new packages. Usually you add the
                 currently installed packages or packages from a lock-file here.
        pinned_packages: Records of packages that are previously selected and CANNOT
                 be changed. If the solver encounters multiple variants of
                 a single package (identified by its name), it will sort the
                 records and select the best possible version. However, if
                 there is a variant available in the `pinned_packages` field it
                 will always select that version no matter what even if that
                 means other packages have to be downgraded.
        additional_packages: Records that are candidates in the solve, without any
                 preference. Unlike `locked_packages`, these packages are not
                 favored. And unlike `pinned_packages`, they do not restrict the candidates
                 for their package. Use them for records already installed in a prefix that
                 may come from channels no longer in `available_packages`. Channel priority
                 treats each record as if it came from the highest-priority channel channel
                 in `available_packages` that contains a package with the same name, or from
                 the highest-priority channel when none does. As a result:
                   - with `ChannelPriority.Strict`, strict channel priority never removes
                     these records, and they never cause a channel record to be removed.
                   - with `ChannelPriority.Flexible`, they compete with records from the same channel
                   - with `ChannelPriority.Disabled`, they compete with all records
                   - with `ChannelPriority.VersionFirst`, they compete with all records and
                     rank with that channel when versions tie
                 A record from a lower-priority channel therefore competes with higher-priority
                 channels. For example, an installed `foo 3.0` from a lower-priority channel is selected
                 over `foo 2.0` from a higher-priority channel
        virtual_packages: A list of virtual packages considered active.
        channel_priority: (Default = ChannelPriority.Strict) How the order of the
                 channels affects the solve, see `ChannelPriority` for available modes.
        timeout:    The maximum time the solver is allowed to run.
        exclude_newer: Exclude any record that is newer than the given datetime,
            or newer than the cutoff produced by subtracting a timedelta from now.
            Records exactly at the cutoff are included.
        timestamp_policy: Applies when `exclude_newer` is set. `"require-timestamp"`
            (default) prefers `indexed_timestamp`, falls back to build `timestamp`,
            and rejects records missing both. `"allow-missing"` uses the same
            precedence but includes missing timestamps. `"require-indexed-timestamp"`
            uses only `indexed_timestamp` and rejects records without it.
        strategy: The strategy to use when multiple versions of a package are available.

            * `"highest"`: Select the highest compatible version of all packages.
            * `"lowest"`: Select the lowest compatible version of all packages.
            * `"lowest-direct"`: Select the lowest compatible version for all
              direct dependencies but the highest compatible version of transitive
              dependencies.
        constraints: Additional constraints that should be satisfied by the solver.
            Packages included in the `constraints` are not necessarily installed,
            but they must be satisfied by the solution.
        package_format_selection: Defines which package formats are selected
        add_pip_as_python_dependency: Add `pip` as a dependency of Python 2 and 3
            package records before solving.
        prefer_flags: Flag matchers (for example `"debug"` or `"cuda:*"`) for build
            variants to prefer. When several variants of the same version are
            available, the solver picks one that carries a matching flag, and falls
            back to the others when none does. A higher version always wins.
        avoid_flags: Flag matchers for build variants to avoid. The solver picks a
            variant without a matching flag when one exists, and falls back otherwise.

    Returns:
        Resolved list of `RepoDataRecord`s.
    """
    # Flatten the groups, remembering the group of every repodata.
    flat_repodata: list[SparseRepoData] = []
    multi_sources: list[str | None] = []
    for entry in sparse_repodata:
        if isinstance(entry, MultiSource):
            for source in entry.sources:
                if not isinstance(source, SparseRepoData):
                    raise TypeError(
                        f"MultiSource '{entry.name}' can only contain SparseRepoData here, got {type(source).__name__}"
                    )
                flat_repodata.append(source)
                multi_sources.append(entry.name)
        else:
            flat_repodata.append(entry)
            multi_sources.append(None)

    return [
        RepoDataRecord._from_py_record(solved_package)
        for solved_package in await py_solve_with_sparse_repodata(
            specs=[
                spec._match_spec if isinstance(spec, MatchSpec) else PyMatchSpec(str(spec), True, True)
                for spec in specs
            ],
            sparse_repodata=[package._sparse for package in flat_repodata],
            multi_sources=multi_sources,
            locked_packages=[package._record for package in locked_packages or []],
            pinned_packages=[package._record for package in pinned_packages or []],
            additional_packages=[package._record for package in additional_packages or []],
            virtual_packages=[
                v_package.into_generic()._generic_virtual_package
                if isinstance(v_package, VirtualPackage)
                else v_package._generic_virtual_package
                for v_package in virtual_packages or []
            ],
            channel_priority=channel_priority.value,
            timeout=int(timeout / datetime.timedelta(microseconds=1)) if timeout else None,
            package_format_selection=package_format_selection.value,
            exclude_newer_timestamp_ms=int(exclude_newer.replace(tzinfo=datetime.timezone.utc).timestamp() * 1000)
            if isinstance(exclude_newer, datetime.datetime)
            else None,
            exclude_newer_duration_seconds=int(exclude_newer.total_seconds())
            if isinstance(exclude_newer, datetime.timedelta)
            else None,
            strategy=strategy,
            timestamp_policy=timestamp_policy,
            add_pip_as_python_dependency=add_pip_as_python_dependency,
            prefer_flags=list(prefer_flags) if prefer_flags is not None else None,
            avoid_flags=list(avoid_flags) if avoid_flags is not None else None,
            constraints=[
                constraint._match_spec
                if isinstance(constraint, MatchSpec)
                else PyMatchSpec(str(constraint), True, True)
                for constraint in constraints
            ]
            if constraints is not None
            else [],
        )
    ]
