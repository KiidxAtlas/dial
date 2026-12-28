#!/usr/bin/env python3
"""Offline regression tests for scripts/embedded-host.py (no Cargo; a stub stands in for the host)."""
import importlib.util
import io
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


def load_launcher():
    path = Path(__file__).resolve().with_name("embedded-host.py")
    spec = importlib.util.spec_from_file_location("embedded_host", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


host = load_launcher()


class EmbeddedHost(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.built = Path(os.path.realpath(tmp.name)) / "dial"
        self.built.write_bytes(b"first build")
        self.launched = []
        self.healthy = True

    def run_stub(self, command, **_):
        if command[0] == "cargo":
            message = {"reason": "compiler-artifact", "target": {"name": "dial", "kind": ["bin"]},
                       "executable": str(self.built)}
            return subprocess.CompletedProcess(command, 0, json.dumps(message), "")
        self.launched.append(command[0])
        return subprocess.CompletedProcess(command, 0 if self.healthy else 1, host.MARKER, "")

    def prepare(self, platform):
        with patch.object(host.sys, "platform", platform):
            return Path(host.prepare("cargo", None, run=self.run_stub, out=io.StringIO()))

    def test_macos_host_survives_cargo_replacing_its_output(self):
        kept = self.prepare("darwin")
        self.assertNotEqual(kept, self.built)
        self.assertFalse(os.path.samefile(kept, self.built), "a hard link is slowed by Cargo's relinking")
        self.assertEqual(self.launched[-1], str(kept), "the exported path itself must be warmed")
        inode = kept.stat().st_ino

        # Cargo replaces its output with identical bytes: the warmed file must stay in place.
        self.built.unlink()
        self.built.write_bytes(b"first build")
        self.assertEqual(self.prepare("darwin"), kept)
        self.assertEqual(kept.stat().st_ino, inode)

    def test_macos_host_follows_a_new_build(self):
        self.prepare("darwin")
        self.built.write_bytes(b"other build")  # same length, so only contents differ
        kept = self.prepare("darwin")
        self.assertEqual(kept.read_bytes(), b"other build")
        self.assertEqual(self.launched[-1], str(kept))

    def test_failed_check_keeps_no_unverified_host(self):
        self.healthy = False
        with self.assertRaises(SystemExit):
            self.prepare("darwin")
        self.assertEqual(list((self.built.parent / "embedded-host").iterdir()), [])

    def test_other_platforms_use_cargos_output(self):
        self.assertEqual(self.prepare("linux"), self.built)
        self.assertEqual(self.launched, [str(self.built)])


if __name__ == "__main__":
    unittest.main()
