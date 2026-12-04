"""Known-answer checks for fetch.py's offline parts: python3 packaging/engine/fetch.test.py"""

import hashlib
import importlib.util
import io
import pathlib
import tarfile
import zipfile
import os
import sys
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("fetch", pathlib.Path(__file__).with_name("fetch.py"))
fetch = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fetch)

assert fetch.archive_name("v1.2.3", "aarch64-apple-darwin") == "dial-v1.2.3-aarch64-apple-darwin.tar.gz"
assert fetch.archive_name("v1.2.3", "x86_64-pc-windows-msvc") == "dial-v1.2.3-x86_64-pc-windows-msvc.zip"

digest = hashlib.sha256(b"x").hexdigest()
sums = f"{'0' * 64}  other.tar.gz\n{digest} *dial-v1-t.tar.gz\n"
assert fetch.expected_sum(sums, "dial-v1-t.tar.gz") == digest
try:
    fetch.expected_sum(sums, "missing.tar.gz")
    raise AssertionError("missing entry accepted")
except SystemExit:
    pass

buf = io.BytesIO()
with tarfile.open(fileobj=buf, mode="w:gz") as t:
    info = tarfile.TarInfo("dial-v1-t/dial")
    info.size = 3
    t.addfile(info, io.BytesIO(b"bin"))
assert fetch.extract(buf.getvalue(), "a.tar.gz", "v1", "t") == b"bin"

buf = io.BytesIO()
with zipfile.ZipFile(buf, "w") as z:
    z.writestr("dial-v1-x-windows/dial.exe", b"exe")
assert fetch.extract(buf.getvalue(), "a.zip", "v1", "x-windows") == b"exe"

class FetchContractTests(unittest.TestCase):
    def run_fixture(self, target, *, bad_checksum=False, omit_binary=False, unsigned=False, replace_fails=False):
        archive = fetch.archive_name("v1", target)
        binary = "dial.exe" if archive.endswith(".zip") else "dial"
        member = f"dial-v1-{target}/{binary if not omit_binary else 'unrelated'}"
        buf = io.BytesIO()
        payload = b"native\x00binary\r\n"
        if binary.endswith(".exe"):
            with zipfile.ZipFile(buf, "w") as z:
                z.writestr(member, payload)
        else:
            with tarfile.open(fileobj=buf, mode="w:gz") as t:
                info = tarfile.TarInfo(member)
                info.size = len(payload)
                t.addfile(info, io.BytesIO(payload))
        data = buf.getvalue()
        checksum = "0" * 64 if bad_checksum else hashlib.sha256(data).hexdigest()
        base = f"{fetch.REPO}/v1"
        assets = {f"{base}/SHA256SUMS": f"{checksum}  {archive}\r\n".encode(), f"{base}/{archive}": data}
        with tempfile.TemporaryDirectory() as tmp:
            out = pathlib.Path(tmp) / "engine 日本語"
            out.mkdir()
            dest = out / (f"dial-{target}" + (".exe" if binary.endswith(".exe") else ""))
            dest.write_bytes(b"previous engine")
            argv = ["fetch.py", target, "--version", "v1", "--out", str(out)]
            if not unsigned:
                argv.append("--allow-unsigned")
            with patch.object(sys, "argv", argv), patch.dict(os.environ, {"DIAL_RELEASE_PUBLIC_KEY": ""}), patch.object(fetch, "fetch", side_effect=assets.__getitem__) as download:
                if unsigned:
                    with self.assertRaisesRegex(SystemExit, "Set DIAL_RELEASE_PUBLIC_KEY"):
                        fetch.main()
                    download.assert_called_once_with(f"{base}/SHA256SUMS")
                elif bad_checksum:
                    with self.assertRaisesRegex(SystemExit, "does not match SHA256SUMS"):
                        fetch.main()
                elif omit_binary:
                    with self.assertRaises(KeyError):
                        fetch.main()
                elif replace_fails:
                    with patch.object(fetch.os, "replace", side_effect=PermissionError("destination in use")):
                        with self.assertRaisesRegex(PermissionError, "destination in use"):
                            fetch.main()
                else:
                    self.assertEqual(fetch.main(), 0)
            if any((bad_checksum, omit_binary, unsigned, replace_fails)):
                self.assertEqual(dest.read_bytes(), b"previous engine")
            else:
                self.assertEqual(dest.read_bytes(), payload)
                if os.name != "nt":
                    self.assertTrue(dest.stat().st_mode & 0o100)
            self.assertEqual(list(out.iterdir()), [dest])

    def test_replaces_previous_binary_with_exact_bytes(self):
        for target in (
            "aarch64-apple-darwin", "x86_64-apple-darwin",
            "aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu",
            "aarch64-pc-windows-msvc", "x86_64-pc-windows-msvc",
        ):
            with self.subTest(target=target):
                self.run_fixture(target)

    def test_bad_checksum_preserves_previous_binary(self):
        self.run_fixture("x86_64-pc-windows-msvc", bad_checksum=True)

    def test_missing_member_preserves_previous_binary(self):
        for target in ("aarch64-apple-darwin", "x86_64-pc-windows-msvc"):
            with self.subTest(target=target):
                self.run_fixture(target, omit_binary=True)

    def test_missing_signing_key_refuses_before_downloading_binary(self):
        self.run_fixture("x86_64-unknown-linux-gnu", unsigned=True)

    def test_replacement_failure_removes_temporary_binary(self):
        self.run_fixture("x86_64-pc-windows-msvc", replace_fails=True)


if __name__ == "__main__":
    unittest.main()
