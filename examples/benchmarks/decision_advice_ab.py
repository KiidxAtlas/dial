#!/usr/bin/env python3
"""Opt-in local Dial investigation pilot: unassigned Decision vs assigned Omni."""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import statistics
import subprocess
import tempfile
import time

import codebase_memory_ab as recall
from cross_agent import binary_identity
from role_lab import endpoint, isolated_environment, usage_from


ARMS = ('off', 'on')
METRICS = ('wall_ms', 'requests', 'input_tokens', 'output_tokens', 'tool_calls', 'tool_errors')


def trial(args, target, prompt, arm):
    config = 'decision_advice = false\n'
    if arm == 'on':
        config = ('decision_advice = true\n[model_roles.decision]\nprovider = "omni"\n'
                  'model = "d1-omni-2b"\nbase_url = "http://127.0.0.1:8080"\n')
    with tempfile.TemporaryDirectory(prefix='dial-advice-') as tmp:
        project, state, env = isolated_environment(Path(tmp))
        recall.populate_workspace(target, project)
        (state / 'config.toml').write_text(config + '[memory]\nbackend = "off"\n', encoding='utf-8')
        cmd = [args.dial, '-p', '--output-format', 'json', '--approval', 'readonly',
               '--no-session', '--no-skills', '--no-rules', '--thinking', 'auto',
               '--endpoint', args.endpoint, '-m', args.model, '--', prompt]
        start = time.monotonic()
        try:
            done = subprocess.run(cmd, cwd=project, env=env, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=args.timeout)
            result = recall._dial_result(done.stdout.decode('utf-8', errors='replace')) or {}
            error = None if done.returncode == 0 and result.get('ok') is True else 'dial_failed'
        except subprocess.TimeoutExpired:
            result, error = {}, 'timeout'
        wall_ms = round((time.monotonic() - start) * 1000)
        calls = result.get('tool_calls')
        usage = usage_from(result)
        answer = result.get('text')
        checked = error is None and isinstance(answer, str) and recall.grade_answer(answer, target)
        return dict(checked=checked, error=error, wall_ms=wall_ms, **usage,
                    tool_calls=len(calls) if calls is not None else None,
                    tool_errors=sum(bool(c.get('is_error')) for c in calls) if calls is not None else None)


def run(args):
    target = recall.make_target('lexical', Path(__file__).resolve().parents[2])
    if not recall.resolve_note(target.root, target, recall.build_note(target))['resolved']:
        raise ValueError('the lexical target no longer matches the grader')
    # No seed and no forced memory navigation: investigate the source files directly.
    prompt = (f'Investigate this repository. Which function {target.behavior}, and which test proves it? '
              'Reply with exactly two lines: `owner: <project-relative path>:<function>` and '
              '`test: <project-relative path>:<test function>`. No other text.')
    report = dict(suite='decision-advice-lexical-v1', model=args.model, endpoint=args.endpoint,
                  timeout_s=args.timeout, prompt=prompt, binary_sha256=binary_identity([args.dial])['binary_sha256'],
                  source_sha256={p: hashlib.sha256((target.root / p).read_bytes()).hexdigest()
                                 for p in target.copies}, pairs=[])
    for i in range(args.pairs):
        order = ARMS if i % 2 == 0 else ARMS[::-1]
        pair = {arm: trial(args, target, prompt, arm) for arm in order}
        off, on = (pair[arm] for arm in ARMS)
        delta = {key: on[key] - off[key] if None not in (on[key], off[key]) else None for key in METRICS}
        report['pairs'].append(dict(order=order, **pair, on_minus_off=delta))
    pairs = report['pairs']
    matched = [p for p in pairs if p['on']['checked'] and p['off']['checked']]
    report['summary'] = {
        'checked': {a: sum(p[a]['checked'] for p in pairs) for a in ARMS},
        'errors': {a: sum(p[a]['error'] is not None for p in pairs) for a in ARMS},
        'matched_successes': len(matched),
        'matched_median_on_minus_off': {
            key: statistics.median(p['on_minus_off'][key] for p in matched)
            if matched and all(p['on_minus_off'][key] is not None for p in matched) else None
            for key in METRICS},
    }
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['run'])
    parser.add_argument('--dial', default='dial')
    parser.add_argument('--model', required=True)
    parser.add_argument('--endpoint', default='http://127.0.0.1:1234/v1')
    parser.add_argument('--pairs', type=int, default=4)
    parser.add_argument('--timeout', type=int, default=180)
    args = parser.parse_args()
    if args.pairs < 1 or args.timeout < 1 or not args.model.strip() or args.model.startswith('-'):
        parser.error('expected positive pairs and timeout and a valid model ID')
    binary = shutil.which(args.dial)
    if not binary:
        parser.error('Dial binary not found')
    args.dial = str(Path(binary).resolve())
    try:
        endpoint(args.endpoint, local=True)
        report = run(args)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
    print(json.dumps(report, indent=2))
    return int(any(report['summary']['errors'].values()))


if __name__ == '__main__':
    raise SystemExit(main())
