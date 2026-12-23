"""Schedule local xtask checks. Receipts are local hints, never publication evidence."""
import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
import hashlib
import importlib.metadata
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import time


STAGES = {
    name: ['test-logic', '--only', name] for name in ('contracts', 'rust', 'web', 'python')
}
STAGES.update({
    'cli': ['test-behavior', '--surface', 'cli'],
    'desktop': ['test-behavior', '--surface', 'desktop'],
    'builds': ['test-builds', '--mode', 'native'],
})
# The Cargo stages share a target directory; only independent suites overlap.
WAVES = [('contracts',), ('rust', 'web', 'python'), ('cli',), ('desktop',), ('builds',)]


def git(*args):
    return subprocess.check_output(['git', *args])


def paths(*args):
    return {os.fsdecode(p) for p in git(*args).split(b'\0') if p}


def changed(base):
    commit = git('rev-parse', '--verify', '--end-of-options', base + '^{commit}').strip().decode()
    return (paths('diff', '--no-renames', '--name-only', '-z', commit, '--')
            | paths('ls-files', '--others', '--exclude-standard', '-z'))


def development_checks(path):
    # Local feedback only. Full preflight uses the stricter input sets below.
    if path.startswith('apps/desktop/src/') and path.endswith(('.ts', '.vue', '.css', '.mjs')):
        return {'web', 'desktop'}
    if path.startswith(('packages/sdk-python/', 'examples/benchmarks/')) and path.endswith('.py'):
        return {'python'}
    if path.startswith(('crates/', 'apps/cli/', 'tests/integration/')) and path.endswith('.rs'):
        return {'contracts', 'rust'}
    return affected(path)


def affected(path):
    # Production Python is embedded in the CLI. Only narrow known isolated suites;
    # shared inputs and unknown paths must invalidate everything.
    if (path.startswith(('packages/sdk-python/', 'examples/benchmarks/', 'runtimes/python/'))
            and Path(path).name.startswith('test_') and path.endswith('.py')):
        return {'python'}
    if path.startswith('apps/desktop/src/') and path.endswith('.test.mjs'):
        return {'web', 'desktop'}
    return set(STAGES)


def digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()


def file_id(path):
    p = Path(path)
    if not p.exists() and not p.is_symlink():
        return None
    if not p.is_file():
        raise ValueError(f'unsupported preflight input: {path}')
    return (p.stat().st_mode, os.readlink(p) if p.is_symlink() else None,
            hashlib.sha256(p.read_bytes()).hexdigest())


def version(*cmd):
    result = subprocess.run(cmd, capture_output=True, check=False)
    return [result.returncode, result.stdout.hex(), result.stderr.hex()]


def fingerprints():
    cargo = os.environ.get('CARGO', 'cargo')
    node = os.environ.get('NODE', 'node')
    # Store only the final digest, never process environment values.
    env = {k: v for k, v in os.environ.items() if k.startswith(
        ('CARGO', 'RUST', 'DIAL_', 'NEXTEST', 'PYTHON', 'NODE', 'GIT_', 'PNPM', 'npm_'))
        or k in ('PATH', 'HOME', 'TMPDIR', 'TEMP', 'TMP', 'CC', 'CXX', 'SDKROOT', 'CI', 'LANG', 'TZ')}
    env.pop('CARGO_MAKEFLAGS', None)  # Cargo's per-process jobserver handles
    tools = [platform.platform(), platform.machine(), sys.version, sys.executable, env,
             version('rustc', '-vV'), version(cargo, '-V'), version(cargo, 'nextest', '--version'),
             version(cargo, 'clippy', '--version'), version(node, '--version'), version('git', '--version'),
             sorted((d.name or '', d.version or '') for d in importlib.metadata.distributions())]
    for path in ['node_modules/.modules.yaml', 'node_modules/.package-lock.json',
                 'apps/desktop/node_modules/.bin/vite', 'apps/desktop/node_modules/.bin/vue-tsc']:
        tools.append(file_id(path))
    inputs = {name: [] for name in STAGES}
    for path in sorted(paths('ls-files', '-z', '--cached', '--others', '--exclude-standard')):
        identity = file_id(path)
        for name in affected(path):
            inputs[name].append((path, identity))
    return {name: digest([tools, STAGES[name], files]) for name, files in inputs.items()}


def run_stage(exe, name):
    start = time.monotonic()
    print(f'preflight: running {name}', flush=True)
    code = subprocess.call([exe, *STAGES[name]])
    print(f'preflight: {name} {"failed" if code else "passed"} ({time.monotonic()-start:.1f}s)', flush=True)
    return code == 0


def schedule(exe, selected, cache, fresh=False):
    before = fingerprints()
    pending = set(selected)
    for name in selected:
        receipt = cache / name
        # Builds materialize artifacts and verify the actual CLI, even on warm runs.
        if not fresh and name != 'builds' and receipt.is_file() and receipt.read_bytes() == before[name].encode():
            print(f'preflight: reused {name}', flush=True)
            pending.remove(name)
        else:
            receipt.unlink(missing_ok=True)
    failures = []
    # A failure is often fixed while later stages still run. Keep going; a stage whose inputs
    # changed just earns no receipt, and the run as a whole cannot pass.
    stale = []
    for wave in WAVES:
        with ThreadPoolExecutor(max_workers=len(wave)) as pool:
            jobs = {pool.submit(run_stage, exe, n): n for n in wave if n in pending}
            for job in as_completed(jobs):
                name = jobs[job]
                if not job.result():
                    failures.append(name)
                elif name != 'builds':
                    if fingerprints()[name] != before[name]:
                        print(f'preflight: {name} inputs changed; result not recorded', flush=True)
                        stale.append(name)
                        continue
                    with tempfile.NamedTemporaryFile(dir=cache, delete=False) as tmp:
                        tmp.write(before[name].encode())
                    os.replace(tmp.name, cache / name)
        if 'contracts' in failures:
            break
    problems = []
    if failures:
        problems.append('failed stages: ' + ', '.join(sorted(failures)))
    if stale or fingerprints() != before:
        names = f' ({", ".join(sorted(stale))})' if stale else ''
        problems.append(f'inputs changed during preflight{names}; rerun')
    if problems:
        raise RuntimeError('; '.join(problems))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('xtask')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--fresh', action='store_true')
    mode.add_argument('--affected', action='store_true')
    parser.add_argument('--base', default='HEAD')
    args = parser.parse_args()
    selected = set(STAGES)
    if args.affected:
        selected = set().union(*(development_checks(p) for p in changed(args.base)))
        if not selected:
            print(f'preflight: no changes against {args.base}')
            return
    # Catch missing Python dependencies and stale standalone locks before compilation.
    if 'python' in selected:
        subprocess.run([sys.executable, '-c', 'import cryptography, tomllib'], check=True)
    cargo = os.environ.get('CARGO', 'cargo')
    for manifest in ['Cargo.toml', 'tests/client-smoke/Cargo.toml']:
        subprocess.run([cargo, 'metadata', '--locked', '--format-version', '1',
                        '--manifest-path', manifest], stdout=subprocess.DEVNULL, check=True)
    cache = Path(os.fsdecode(git('rev-parse', '--absolute-git-dir').rstrip())) / 'dial-preflight'
    cache.mkdir(exist_ok=True)
    # Serialize publishers, including --fresh invalidation. OS locks die with the runner.
    with (cache / 'lock').open('a+b') as lock:
        if os.name == 'nt':
            import msvcrt
            msvcrt.locking(lock.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        schedule(args.xtask, selected, cache, args.fresh)


if __name__ == '__main__':
    try:
        main()
    except (RuntimeError, ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(f'preflight: {error}')
