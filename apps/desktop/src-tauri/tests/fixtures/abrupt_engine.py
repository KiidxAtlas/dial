"""Test-only owner of an Engine subprocess. The worker uses its real stdio directly."""

import os
from pathlib import Path
import subprocess
import sys
import time


def main():
    marker = Path(os.environ["DIAL_TEST_CRASH_MARKER"])
    child = subprocess.Popen([os.environ["DIAL_TEST_REAL_ENGINE"], "rpc", *sys.argv[1:]])
    try:
        deadline = time.monotonic() + 90
        while child.poll() is None:
            if marker.is_file():
                child.kill()
                marker.with_suffix(".killed").touch()
                child.wait(timeout=10)
                assert child.returncode != 0, "Engine exited normally instead of being killed"
                return 0
            if time.monotonic() >= deadline:
                raise TimeoutError("Crash signal was not received")
            time.sleep(0.02)
        raise RuntimeError(f"Engine exited before the crash signal: {child.returncode}")
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=10)


if __name__ == "__main__":
    sys.exit(main())
