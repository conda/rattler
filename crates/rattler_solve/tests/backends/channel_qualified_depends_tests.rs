//! Dependencies that name a channel (`channel::name`) bind to that channel.

use super::helpers::{PackageBuilder, SolverCase, run_solver_cases};
use rattler_conda_types::{GenericVirtualPackage, RepoDataRecord};
use rattler_solve::{ChannelPriority, SolverImpl};

fn package(name: &str, version: &str, channel: &str) -> RepoDataRecord {
    PackageBuilder::new(name)
        .version(version)
        .channel(&format!("https://conda.anaconda.org/{channel}/"))
        .build()
}

pub(super) fn channel_qualified_depends<T: SolverImpl + Default>() {
    let foo_pkg = PackageBuilder::new("foo")
        .version("1.0")
        .channel("https://conda.anaconda.org/chan-high/")
        .depends(["chan-low::zlib"])
        .build();
    let zlib_high = package("zlib", "2.0", "chan-high");
    let zlib_low = package("zlib", "1.0", "chan-low");

    let pinner = PackageBuilder::new("pinner")
        .version("1.0")
        .channel("https://conda.anaconda.org/chan-high/")
        .depends(["chan-low::zlib"])
        .build();
    let bar_pkg = PackageBuilder::new("bar")
        .version("1.0")
        .channel("https://conda.anaconda.org/chan-high/")
        .depends(["zlib >=2"])
        .build();

    let zlib_other = PackageBuilder::new("zlib")
        .version("3.0")
        .channel("https://conda.anaconda.org/other-chan-low/")
        .build();
    let zlib_mirror = PackageBuilder::new("zlib")
        .version("1.0")
        .channel("https://mirror.example.com/chan-low/")
        .build();
    let zlib_no_channel = PackageBuilder::new("zlib").version("1.0").build();

    let foo_cuda = PackageBuilder::new("foo")
        .version("1.0")
        .channel("https://conda.anaconda.org/chan-high/")
        .depends(["chan-low::__cuda >=11"])
        .build();
    let cuda_virtual = GenericVirtualPackage {
        name: "__cuda".parse().unwrap(),
        version: "12.0".parse().unwrap(),
        build_string: "0".parse().unwrap(),
    };

    run_solver_cases::<T>(&[
        SolverCase::new("a channel-qualified dependency is bound to its channel")
            .repository([foo_pkg.clone(), zlib_high.clone()])
            .repository([zlib_low.clone()])
            .channel_priority(ChannelPriority::Flexible)
            .specs(["foo"])
            .expect_present([&zlib_low])
            .expect_absent([&zlib_high]),
        SolverCase::new("a channel-qualified dependency of an unselected package does not apply")
            .repository([pinner.clone(), bar_pkg.clone(), zlib_high.clone()])
            .repository([zlib_low.clone()])
            .channel_priority(ChannelPriority::Flexible)
            .specs(["bar"])
            .expect_present([&zlib_high])
            .expect_absent([&zlib_low]),
        SolverCase::new("a channel-qualified dependency matches a mirror of its channel")
            .repository([zlib_other.clone()])
            .repository([foo_pkg.clone(), zlib_high.clone()])
            .repository([zlib_mirror.clone()])
            .channel_priority(ChannelPriority::Flexible)
            .specs(["foo"])
            .expect_present([&zlib_mirror])
            .expect_absent([&zlib_high, &zlib_other]),
        SolverCase::new("a channel-qualified dependency matches a record without a channel")
            .repository([foo_pkg.clone()])
            .repository([zlib_no_channel.clone()])
            .channel_priority(ChannelPriority::Flexible)
            .specs(["foo"])
            .expect_present([&zlib_no_channel]),
        SolverCase::new("a channel qualifier on a virtual package does not constrain it")
            .repository([foo_cuda.clone()])
            .virtual_packages(vec![cuda_virtual])
            .channel_priority(ChannelPriority::Flexible)
            .specs(["foo"])
            .expect_present([&foo_cuda]),
        SolverCase::new("a channel-qualified dependency is honored under strict priority")
            .repository([foo_pkg.clone(), zlib_high.clone()])
            .repository([zlib_low.clone()])
            .channel_priority(ChannelPriority::Strict)
            .specs(["foo"])
            .expect_present([&zlib_low])
            .expect_absent([&zlib_high]),
        SolverCase::new("an unqualified request keeps strict priority")
            .repository([foo_pkg.clone(), zlib_high.clone()])
            .repository([zlib_low.clone()])
            .channel_priority(ChannelPriority::Strict)
            .specs(["zlib"])
            .expect_present([&zlib_high])
            .expect_absent([&zlib_low]),
        SolverCase::new(
            "an unqualified dependency cannot use a lower channel under strict priority",
        )
        .repository([foo_pkg.clone(), bar_pkg.clone(), zlib_high.clone()])
        .repository([zlib_low.clone()])
        .channel_priority(ChannelPriority::Strict)
        .specs(["foo", "bar"])
        .expect_unsolvable(),
    ]);
}
