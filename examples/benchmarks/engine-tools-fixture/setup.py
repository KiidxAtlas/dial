"""Synthetic benchmark inputs; never fetch, build, or import a dependency."""

import os
import pathlib
import sys


def seed(project, cargo_home):
    # The middle row exceeds the initial raw-read budget in bytes, not characters.
    raw = "first\n" + "β雪🦉" * 180 + "\nlast\n"
    (project / "raw.txt").write_bytes(raw.encode("utf-8"))
    (project / "grep-probe.txt").write_bytes(b"before\nneedle\nafter\nunrelated\n")

    def lock(directory, version):
        directory.mkdir(parents=True, exist_ok=True)
        (directory / "Cargo.lock").write_text(
            'version = 4\n[[package]]\nname = "smoke-pinned"\n'
            f'version = "{version}"\n'
            'source = "registry+https://github.com/rust-lang/crates.io-index"\n',
            encoding="utf-8",
        )

    lock(project, "9.8.7")
    lock(project / "apps" / "nested", "1.4.2")
    for version, marker in [("1.4.2", "nested-selected"), ("9.8.7", "root-decoy")]:
        package = cargo_home / "registry" / "src" / "fixture-index" / f"smoke-pinned-{version}"
        (package / "src").mkdir(parents=True)
        (package / "Cargo.toml").write_text(
            f'[package]\nname = "smoke-pinned"\nversion = "{version}"\n', encoding="utf-8"
        )
        (package / "src" / "lib.rs").write_text(
            f'pub const FIXTURE: &str = "{marker}";\n', encoding="utf-8"
        )


def make_glob_inputs(project):
    # Workspace cloning doesn't necessarily preserve mtimes. Seed the disposable case copy.
    directory = project / "mtime"
    directory.mkdir()
    for name, rank in [("a", 1), ("b", 3), ("c", 2), ("d", 3), ("e", 2)]:
        path = directory / f"{name}.probe"
        path.touch()
        timestamp = 1_700_000_000 + rank * 10
        os.utime(path, (timestamp, timestamp))
    (directory / "decoy.txt").touch()


if __name__ == "__main__":
    if len(sys.argv) == 1:
        make_glob_inputs(pathlib.Path.cwd())
    else:
        project, cargo_home = map(pathlib.Path, sys.argv[1:])
        seed(project, cargo_home)
