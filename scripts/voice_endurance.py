#!/usr/bin/env python3
"""Accelerated noisy listener replay; sample the test process, not Cargo or rustc."""

import argparse
import os
from pathlib import Path
import re
import subprocess


TEST = "voice::listener::tests::replay::voice_endurance"


def output(*args):
    return subprocess.check_output(args, text=True, stderr=subprocess.DEVNULL, timeout=5)


def resources(pid):
    if os.name == "nt":
        fields = output(
            "powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
            f"$p=Get-Process -Id {pid} -ErrorAction Stop; "
            "[long]($p.WorkingSet64/1024); $p.Threads.Count; $p.HandleCount; "
            "[long]$p.TotalProcessorTime.TotalMilliseconds",
        ).split()
        rss, threads, handles, cpu = map(int, fields)
    else:
        rss, clock = output("ps", "-p", pid, "-o", "rss=,time=").split()
        minutes, seconds = clock.split(":")[-2:]
        hours = int(clock.split(":")[0]) if clock.count(":") == 2 else 0
        cpu = round((hours * 3600 + int(minutes) * 60 + float(seconds)) * 1000)
        if Path(f"/proc/{pid}/task").is_dir():
            threads = len(os.listdir(f"/proc/{pid}/task"))
            handles = len(os.listdir(f"/proc/{pid}/fd"))
        else:
            threads = len(output("ps", "-M", "-p", pid).splitlines()) - 1
            files = output("lsof", "-nP", "-p", pid, "-Ff")
            handles = len(re.findall(r"^f\d+", files, re.M))
    return dict(rss_kib=int(rss), threads=threads, fds_or_handles=handles, cpu_ms=cpu)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("duration", choices=("30m", "2h", "8h"), help="simulated audio time")
    args = parser.parse_args()
    command = [
        "cargo", "test", "--locked", "-p", "dial-tools", "--lib", TEST,
        "--", "--ignored", "--exact", "--nocapture",
    ]
    samples = []
    with subprocess.Popen(
        command, cwd=Path(__file__).resolve().parents[1],
        env=dict(os.environ, DIAL_VOICE_ENDURANCE=args.duration),
        stdout=subprocess.PIPE, text=True,
    ) as process:
        for line in process.stdout:
            print(line, end="", flush=True)
            marker = re.search(r"endurance_pid=(\d+)", line)
            if marker:
                try:
                    samples.append(resources(marker[1]))
                except (OSError, subprocess.SubprocessError, ValueError) as error:
                    print(f"resource snapshot unavailable: {error}")
        if process.wait():
            return process.returncode
    if not samples:
        parser.error("no resource samples; check the test filter and process monitor")
    for key in samples[0]:
        values = [sample[key] for sample in samples]
        print(f"{key} samples={len(values)} first={values[0]} sampled_peak={max(values)} last={values[-1]}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
