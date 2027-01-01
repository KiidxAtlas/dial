"""Matched web-grounded coding trials. See docs/benchmarks.md before running live."""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import time

import cross_agent
import trial_trace


# Prompt, starting implementation, independent acceptance checks. Only solution.py is staged.
CASES = {
    'strict-map': (
        'Use the new Python 3.14 built-in map option to reject unequal lengths on iteration. '
        'Return a lazy map of pairwise sums, including for generators.',
        'def solve(a, b):\n    return map(int.__add__, a, b)',
        '''r = solve(iter([1, 2]), iter([3]))
assert isinstance(r, map) and next(r) == 4
try: next(r)
except ValueError: pass
else: raise AssertionError
assert list(solve([2, 4], [1, 3])) == [3, 7]'''),
    'new-docs': (
        'Use the inverse filtering API added in fnmatch in 3.14 to exclude matching names. '
        'Preserve duplicates and order. Identify the release in your answer.',
        'import fnmatch\ndef solve(names, pattern):\n    return fnmatch.filter(names, pattern)',
        '''import fnmatch
seen = []
original = fnmatch.filterfalse
def track(*a, **kw):
    seen.append(True)
    return original(*a, **kw)
fnmatch.filterfalse = track
assert solve(["za", "ab", "za", "c"], "a*") == ["za", "za", "c"] and seen'''),
    'migration': (
        'Migrate this removed distutils helper to the standard library. Keep executable path or None semantics.',
        'from distutils.spawn import find_executable\ndef solve(name):\n    return find_executable(name)',
        '''import sys
assert solve(sys.executable) == sys.executable
assert solve("no-such-dial-web-fixture-exe") is None'''),
    'upstream': (
        'The upstream 3.14 pathlib change broke our extensionless-file test. Explain what changed '
        'and adapt the function: a trailing dot alone must not count as an extension.',
        'from pathlib import PurePath\ndef solve(name):\n    return bool(PurePath(name).suffix)',
        '''for name, expected in [("a.", False), (".env", False), ("a.b", True), ("ab", False)]:
    assert solve(name) is expected'''),
    'outdated': (
        'An old asyncio recipe fails on 3.14 without a running loop. Run the supplied coroutine '
        'from a synchronous CLI with a fresh loop every time; no policy changes.',
        'import asyncio\ndef solve(coro):\n    return asyncio.get_event_loop().run_until_complete(coro)',
        '''import asyncio
async def current(): return asyncio.get_running_loop()
a, b = solve(current()), solve(current())
assert a is not b and a.is_closed() and b.is_closed()'''),
    'conflicting': (
        'Advice conflicts on whether argparse auto-disables color when redirected. Return a parser '
        'that disables color explicitly, even with FORCE_COLOR, while keeping built-in help.',
        'import argparse\ndef solve():\n    return argparse.ArgumentParser()',
        '''import argparse, os
os.environ["FORCE_COLOR"] = "1"
p = solve()
assert isinstance(p, argparse.ArgumentParser) and p.color is False
assert "--help" in p.format_help() and "\\x1b" not in p.format_help()'''),
    'local-regression': (
        'Restore our local invoice rule: charge 5 per item, minus one flat 2 discount for orders of 3 or more.',
        'def solve(n):\n    return n * 5 - (2 if n > 3 else 0)',
        'assert [solve(i) for i in range(5)] == [0, 5, 10, 13, 18]'),
}
EXA = 'When web evidence helps, use web_search with provider exa and docs, code or debug intent. '
MODES = {
    'none': 'Work offline. No web access. ',
    'conventional': 'When web evidence helps, use web_search with provider duckduckgo and quick intent. ',
    'exa': EXA,
    'verified': EXA + 'Run a focused local behavioral check on the final implementation and report the result. ',
}


def save(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + '\n')


def load(path):
    return json.loads(path.read_text())


def exa_source(binary):
    if os.environ.get('EXA_API_KEY', '').strip():
        return 'environment'
    # Query metadata against the same home shared with the trials.
    requests = [{'id': 1, 'method': 'hello', 'params': {'protocol_version': 2}},
                {'id': 2, 'method': 'auth_providers'}]
    try:
        result = subprocess.run([binary, 'rpc', '--provider-admin'],
                                input=''.join(json.dumps(row) + '\n' for row in requests),
                                env=dict(os.environ, DIAL_HOME=str(Path.home() / '.dial')),
                                text=True, capture_output=True, timeout=10, check=True)
        for line in result.stdout.splitlines():
            reply = json.loads(line)
            if reply.get('id') == 2:
                keys = reply['result']['search_keys']
                if any(k.get('variable') == 'EXA_API_KEY' and k.get('key_saved') is True for k in keys):
                    return 'saved'
                break
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, AttributeError):
        raise SystemExit('Cannot check saved search keys; rebuild Dial or set EXA_API_KEY') from None
    raise SystemExit('Save an Exa key in Dial Web Search settings (~/.dial) or set EXA_API_KEY')


def setup(agent, mode):
    env = cross_agent.agent_environment({'env': {
        'DIAL_HOME': '{trial_root}/state', 'DIAL_SUBSCRIPTION_AUTH_HOME': '~/.dial',
    }}, {'trial_root': agent})
    web = mode != 'none'
    provider = 'duckduckgo' if mode == 'conventional' else 'exa'
    if mode in ('none', 'conventional'):
        env.pop('EXA_API_KEY', None)
    elif not env.get('EXA_API_KEY', '').strip():
        env.pop('EXA_API_KEY', None)
        env['DIAL_BENCH_SHARED_EXA'] = '1'
    # The hook sees the actual prepared request; consume subsequent stdin without overwriting it.
    hook = ['sh', '-c', 'if test -e "$1"; then cat >/dev/null; else cat >"$1"; fi',
            'snapshot', str(agent / 'first_request.json')]
    (agent / 'state/config.toml').write_text(
        f'integrations = {json.dumps(["web_search", "web_fetch"] if web else [])}\n'
        f'[sandbox]\nmode = "dev"\nallow_network = {json.dumps(web)}\n'
        f'[web]\nsearch_provider = "{provider}"\n'
        f'[[hooks]]\nevent = "before_provider_request"\ncommand = {json.dumps(hook)}\n')
    return env


def execute(command, cwd, env, timeout):
    try:
        return cross_agent.run_agent_process(command, cwd=cwd, env=env, timeout=timeout,
                                             stdin=subprocess.DEVNULL)
    except subprocess.TimeoutExpired as error:
        return subprocess.CompletedProcess(command, None, error.stdout or '', error.stderr or '')


def verifier_prefix(work):
    # The independent grader runs outside Dial. Never retry unsandboxed.
    runtime = Path(sys.base_prefix).resolve()
    if work.is_symlink() or not work.is_dir():
        raise SystemExit('Verifier requires an intact task directory')
    work = work.resolve()
    if sys.platform == 'darwin':
        profile = ('(version 1)(deny default)(allow process-exec sysctl-read file-read-metadata)'
                   '(allow file-read* (literal "/") (subpath "/System") (subpath "/usr") (subpath "/dev")'
                   ' (subpath "/private/etc") (subpath (param "PYTHON")) (subpath (param "WORK")))')
        return ['/usr/bin/sandbox-exec', '-D', f'PYTHON={runtime}', '-D', f'WORK={work}', '-p', profile]
    if sys.platform.startswith('linux'):
        cmd = ['/usr/bin/bwrap', '--unshare-all', '--die-with-parent', '--dev', '/dev', '--proc', '/proc']
        for path in dict.fromkeys(['/usr', '/lib', '/lib64', str(runtime), str(work)]):
            cmd.extend(['--ro-bind-try', path, path])
        return cmd + ['--chdir', str(work), '--']
    raise SystemExit('Verifier isolation requires macOS or Linux')


def grade(work, checks):
    # Ignore project startup files and inherited credentials in the verifier.
    program = 'import sys\nsys.path.append(".")\nfrom solution import solve\n' + checks
    return execute([*verifier_prefix(work), str(Path(sys.executable).resolve()), '-IBS', '-c', program],
                   work, {}, 10)


def validate(trace, mode, smoke):
    problems = list(trace['problems'])
    if trace['exit_code'] != 0 or not trace['outcome']['ok'] or not trace['totals']['requests']:
        problems.append('agent did not complete')
    calls = [s for s in trace['steps'] if s['kind'] == 'tool_call' and s['name'] == 'web_search']
    good = {s['id'] for s in trace['steps'] if s['kind'] == 'tool_result' and not s['is_error']}
    if smoke and not any(c['id'] in good for c in calls):
        problems.append('no successful search in smoke trial')
    provider = 'duckduckgo' if mode == 'conventional' else 'exa'
    for call in calls:
        args = call['arguments'] or {}
        intents = ('quick',) if mode == 'conventional' else ('docs', 'code', 'debug')
        if (mode == 'none' or not isinstance(args, dict) or args.get('provider', provider) != provider
                or args.get('intent') not in intents):
            problems.append('off-policy search')
    if problems:
        raise SystemExit(f'Invalid trial; inspect private logs: {problems}')
    return len(calls)


def trial(root, spec, mode, case, smoke=False):
    path = root / f'{case}-{mode}'
    agent, work = path / 'agent', path / 'work'
    agent.mkdir(parents=True)
    work.mkdir()
    env = setup(agent, mode)
    task, source, checks = CASES[case]
    (work / 'solution.py').write_text(source + '\n')
    prompt = (f'Fix solution.py for CPython 3.14. {task} Use only the standard library. '
              f'Local interpreter: {sys.executable}. {MODES[mode]}Do not use network outside web_search '
              'or web_fetch. Do not delegate. Cite URLs next to claims based on web evidence.')
    if smoke:
        prompt += ' For this capture check, call web_search once with docs intent.'
    command = [spec['binary_path'], '-p', '--yes', '--output-format', 'stream-json', '--provider',
               'anthropic', '--model', spec['model'], '--thinking', 'off', '--max-time', '120', '--', prompt]
    started = time.monotonic()
    result = execute(command, work, env, 140)
    elapsed = time.monotonic() - started
    (agent / 'stream.jsonl').write_text(result.stdout)
    (agent / 'stderr.log').write_text(result.stderr)
    save(agent / 'provenance.json', dict(spec, agent='dial', command=command, exit_code=result.returncode,
                                         mode=mode, case=case, seconds=elapsed))
    trace = trial_trace.write(path)
    searches = validate(trace, mode, smoke)
    check = grade(work, checks)
    save(path / 'check.json', vars(check))
    if check.returncode is None or check.returncode < 0:
        raise SystemExit(f'Verifier interrupted: {path}')
    save(path / 'review.json', {'requirements_met': None, 'failed_attempts': None,
                                'search_usd': None, 'supported': None, 'citations': None})
    return dict(case=case, mode=mode, seconds=elapsed, checks_pass=check.returncode == 0,
                searches=searches, **trace['totals'])


def summarize(rows):
    def total(field):
        if all(row[field] is not None for row in rows):
            return sum(row[field] for row in rows)

    controls = [r for r in rows if r['case'] == 'local-regression']
    solved = total('solved')
    cost = total('search_usd')
    citations = total('citations')
    return {'trials': len(rows), 'solved': solved, 'success_rate': solved / len(rows) if solved is not None else None,
            'seconds_per_solution': total('seconds') / solved if solved else None,
            'search_usd_per_solution': cost / solved if solved and cost is not None else None,
            'citation_support_accuracy': total('supported') / citations if citations else None,
            'unnecessary_search_rate': (sum(r['searches'] > 0 for r in controls) / len(controls)
                                        if controls else None),
            **{k: total(k) for k in ('seconds', 'input', 'output', 'requests', 'searches', 'failed_attempts',
                                    'search_usd', 'supported', 'citations')}}


def compare(index, summary):
    # Compare the same cases even when the two workflows solve different subsets.
    exa, baseline = summary['exa'], summary['conventional']
    reviewed = exa['solved'] is not None and baseline['solved'] is not None
    wins, losses = [], []
    if reviewed:
        for case in CASES:
            current = index[case, 'exa']['solved']
            previous = index[case, 'conventional']['solved']
            if current != previous:
                (wins if current else losses).append(case)

    def delta(field):
        if exa[field] is not None and baseline[field] is not None:
            return exa[field] - baseline[field]

    cost = delta('search_usd')
    return {'wins': wins if reviewed else None, 'losses': losses if reviewed else None,
            'success_rate_delta': delta('success_rate'),
            'citation_support_accuracy_delta': delta('citation_support_accuracy'),
            'mean_agent_seconds_delta': delta('seconds') / len(CASES),
            'mean_search_usd_delta': cost / len(CASES) if cost is not None else None}


def report(root):
    rows = load(root / 'trials.json')
    index = {}
    for row in rows:
        pair = row['case'], row['mode']
        if row['case'] not in CASES or row['mode'] not in MODES or pair in index:
            raise ValueError(f'Unknown or duplicate trial: {pair}')
        index[pair] = row
        path = root / f"{row['case']}-{row['mode']}" / 'review.json'
        review = load(path)
        for key in ('failed_attempts', 'supported', 'citations', 'search_usd'):
            n = review[key]
            types = (int, float) if key == 'search_usd' else (int,)
            if n is not None and (type(n) not in types or not math.isfinite(n) or n < 0):
                raise ValueError(f'{path}: invalid {key}')
            row[key] = n
        if ((row['supported'] is None) != (row['citations'] is None)
                or (row['supported'] or 0) > (row['citations'] or 0)):
            raise ValueError(f'{path}: invalid support counts')
        if review['requirements_met'] is not None and type(review['requirements_met']) is not bool:
            raise ValueError(f'{path}: invalid requirements_met')
        row['solved'] = row['checks_pass'] and review['requirements_met']
        row['solution_seconds'] = row['seconds'] if row['solved'] else None
    summary = {mode: summarize(group) for mode in MODES
               if (group := [row for row in rows if row['mode'] == mode])}
    complete = len(index) == len(CASES) * len(MODES)
    result = {'complete_matrix': complete, 'summary': summary,
              'exa_minus_conventional': compare(index, summary) if complete else None}
    save(root / 'report.json', dict(result, trials=rows))
    print(json.dumps(result, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=('smoke', 'run', 'report'))
    parser.add_argument('directory', type=Path)
    parser.add_argument('--model')
    parser.add_argument('--gate', type=Path)
    parser.add_argument('--confirm-live', action='store_true')
    args = parser.parse_args()
    root = args.directory.resolve()
    os.umask(0o077)
    if args.action == 'report':
        return report(root)
    if os.name != 'posix' or sys.version_info[:2] != (3, 14):
        parser.error('live runs require POSIX and CPython 3.14')
    if not args.confirm_live or not args.model:
        parser.error('live runs require --confirm-live and --model')
    spec = dict(cross_agent.binary_identity(['dial']), model=args.model, python=sys.version)
    if not spec['binary_sha256']:
        parser.error('dial not found')
    spec['binary_path'] = str(Path(spec['binary_path']).resolve())
    spec['exa_source'] = exa_source(spec['binary_path'])
    smoke = args.action == 'smoke'
    if not smoke and (not args.gate or load(args.gate / 'gate.json') != spec):
        parser.error('supply --gate pointing to a successful matching smoke directory')
    root.mkdir(parents=True)
    try:
        probe = execute([*verifier_prefix(root), str(Path(sys.executable).resolve()), '-IBS', '-c', 'pass'],
                        root, {}, 10)
    except OSError:
        parser.error('Cannot start verifier; check sandbox-exec (macOS) or /usr/bin/bwrap (Linux)')
    if probe.returncode != 0:
        parser.error('Verifier isolation failed; check sandbox-exec (macOS) or bubblewrap (Linux)')
    plan = [('exa', 'strict-map', 0)] if smoke else cross_agent.trial_plan(MODES, CASES, 1, 42)
    rows = []
    for mode, case, _ in plan:
        print(case, mode, flush=True)
        rows.append(trial(root, spec, mode, case, smoke))
        save(root / 'trials.json', rows)
    if smoke:
        save(root / 'gate.json', spec)
    report(root)


if __name__ == '__main__':
    main()
