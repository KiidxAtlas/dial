/// Tracked inputs of the root package: `src`, the manifest and build script, and the files outside
/// `src` embedded with `include_str!`/`include_bytes!`. Keep in sync when embedding a new file from
/// outside `src`. The workspace crates watch their own sources, and the revision and dirty state
/// live in `crates/dial-build-info/build.rs`.
const INPUTS: &[&str] = &[
    "src",
    "Cargo.toml",
    "build.rs",
    "../../Cargo.toml",
    "../../Cargo.lock",
    "../../packages/viewers/src",
    "../../runtimes",
    "../../CHANGELOG.md",
    "../../examples/benchmarks/efficiency.toml",
    "../../runtimes/python/dial_laya_server.py",
    "../../runtimes/python/dial_server.py",
    "../../runtimes/python/dial_steering.py",
    "../../runtimes/python/dial_tool_grammar.py",
    "../../runtimes/python/dial_weights.py",
    "../../runtimes/python/dial_worker.py",
    "../../runtimes/python/laya-requirements.txt",
    "../../runtimes/python/pyproject.toml",
    "../../runtimes/python/uv.lock",
];

fn main() {
    // Windows executables otherwise start with a 1 MiB main stack under MSVC.
    // RPC setup exceeds that reserve in unoptimized builds before it emits `ready`.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        println!("cargo:rustc-link-arg-bin=dial=/STACK:8388608");
    }
    for path in INPUTS {
        println!("cargo:rerun-if-changed={path}");
    }
}
