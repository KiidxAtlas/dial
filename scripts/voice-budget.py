#!/usr/bin/env python3
"""Summarize DIAL_VOICE_TIMINGS=1 stderr from stdin. Never echo input lines.

Example: python3 scripts/voice-budget.py --budget synthesis_ms=500 < timings.log
Percentiles use nearest rank. Player calls/returns are software proxies, not
speaker measurements. Session-relative timestamps aren't elapsed durations;
never join utterance IDs across potentially interleaved listeners.
"""

import argparse
import collections
import re
import sys


STAGES = {
    "opened_at_ms",
    "retry_opened_at_ms",
    "hearing_to_preview_ms",
    "hearing_to_final_ms",
    "admission_and_decode_ms",
    "synthesis_ms",
    "turn_to_first_play_call_ms",
    "clip_to_play_call_ms",
    "interrupt_to_player_return_ms",
}


def budget(value):
    stage, _, limit = value.partition("=")
    if stage not in STAGES or not re.fullmatch(r"[0-9]{1,12}", limit):
        raise argparse.ArgumentTypeError("expected a known stage and integer millisecond limit")
    return stage, int(limit)


def collect(lines):
    samples = collections.defaultdict(list)
    for line in lines:
        if not line.startswith("voice "):
            continue
        fields = line.split()[1:]
        for field in fields:
            stage, _, value = field.partition("=")
            if stage not in STAGES or not re.fullmatch(r"[0-9]{1,12}", value):
                continue
            if stage == "opened_at_ms" and any(
                re.fullmatch(r"retry=(true|[1-9][0-9]*)", item) for item in fields
            ):
                stage = "retry_opened_at_ms"
            samples[stage].append(int(value))
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog="Stages: " + ", ".join(sorted(STAGES)))
    parser.add_argument("--budget", type=budget, action="append", default=[], metavar="STAGE=P95_MS",
                        help="fail if missing or above the inclusive p95 limit (repeatable)")
    args = parser.parse_args()
    limits = dict(args.budget)
    if len(limits) != len(args.budget):
        parser.error("duplicate stage budget")
    samples = collect(sys.stdin)
    if not samples:
        print("No voice duration samples", file=sys.stderr)
        return 1
    failed = False
    for stage in sorted(samples.keys() | limits.keys()):
        values = sorted(samples[stage])
        if not values:
            print(f"{stage} n=0 MISSING")
            failed = True
            continue
        n = len(values)
        p50 = values[(50 * n - 1) // 100]
        p95 = values[(95 * n - 1) // 100]
        status = ""
        if stage in limits:
            over = p95 > limits[stage]
            failed |= over
            status = f" limit={limits[stage]} " + ("FAIL" if over else "PASS")
        print(f"{stage} n={n} p50={p50} p95={p95} max={values[-1]}{status}")
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
