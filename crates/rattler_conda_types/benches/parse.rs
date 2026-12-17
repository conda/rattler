use criterion::{Criterion, criterion_group, criterion_main};
use rattler_conda_types::Version;
use rattler_conda_types::package::{PackageFile, PathsJson};
use std::hint::black_box;

fn criterion_benchmark(c: &mut Criterion) {
    c.bench_function("parse simple version", |b| {
        b.iter(|| black_box("3.11.4").parse::<Version>());
    });
    c.bench_function("parse complex version", |b| {
        b.iter(|| black_box("1!1.0b2.post345.dev456+3.2.20.rc3").parse::<Version>());
    });
    c.bench_function("parse logical constraint", |b| {
        b.iter(|| black_box(">=3.1").parse::<Version>());
    });
    c.bench_function("parse wildcard constraint", |b| {
        b.iter(|| black_box("3.1.*").parse::<Version>());
    });
    c.bench_function("parse simple version spec", |b| {
        b.iter(|| black_box(">=3.1").parse::<Version>());
    });
    c.bench_function("parse complex version spec", |b| {
        b.iter(|| black_box("(>=2.1.0,<3.0)|(~=3.2.1,~3.2.2.1)|(==4.1)").parse::<Version>());
    });
}

fn paths_json(c: &mut Criterion) {
    let sha256 = "a".repeat(64);
    let entries = (0..10_000)
        .map(|index| serde_json::json!({
            "_path": format!("lib/python3.13/site-packages/example/data/subdir/file_{index}.py"),
            "path_type": "hardlink",
            "sha256": sha256,
            "size_in_bytes": 1024,
        }))
        .collect::<Vec<_>>();
    let manifest = serde_json::json!({"paths_version": 1, "paths": entries}).to_string();
    c.bench_function("parse paths.json with 10000 files", |b| {
        b.iter(|| PathsJson::from_slice(black_box(manifest.as_bytes())).expect("valid paths.json"));
    });
}

criterion_group!(benches, criterion_benchmark, paths_json);
criterion_main!(benches);
