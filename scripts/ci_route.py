"""Select lightweight CI only for verified changes to the tested tree."""
import json
import os
import re
import subprocess
import sys


ASSET = re.compile(rb'docs/images/readme/[A-Za-z0-9_-]+\.png')
DOC = re.compile(rb'docs/[A-Za-z0-9_-]+\.md')
DESKTOP_CSS = re.compile(rb'apps/desktop/src/(?:[A-Za-z0-9_-]+/)*[A-Za-z0-9_-]+\.css')
SDK_PYTHON = re.compile(rb'packages/sdk-python/(?:dial_sdk|examples|tests|tests/fixtures)/[A-Za-z0-9_]+\.py')


def changed_paths(diff):
    # --raw --no-renames -z: alternating metadata and literal filenames. Both sides of a
    # rename must qualify. Reject mode changes, executable files, submodules and symlinks.
    if diff is None:
        return None
    fields = diff.split(b'\0')
    if fields.pop() or len(fields) % 2:
        return None
    for meta in fields[::2]:
        if not re.fullmatch(rb':(?:100644 100644|000000 100644|100644 000000) [0-9a-f]+ [0-9a-f]+ [AMD]', meta):
            return None
    return fields[1::2]


def path_scope(path):
    if path == b'README.md' or ASSET.fullmatch(path):
        return 'readme'
    # The experimental settings ledger is included by dial-llm's Rust tests.
    if DOC.fullmatch(path) and path != b'docs/benchmarks.md':
        return 'docs'
    if DESKTOP_CSS.fullmatch(path):
        return 'desktop-css'
    if SDK_PYTHON.fullmatch(path):
        return 'sdk-python'
    return 'full'


def diff_scope(diff):
    scopes = {path_scope(path) for path in changed_paths(diff) or ()}
    if scopes == {'docs', 'readme'}:
        return 'docs'
    return scopes.pop() if len(scopes) == 1 else 'full'


def tested_diff(event, base, head, *, forced=False):
    if (os.environ.get('FULL_CI') == 'true'
            or event not in ('pull_request', 'push') or (event == 'push' and forced)
            or not all(re.fullmatch(r'[0-9a-f]{40}', ref) for ref in (base, head))):
        return None
    try:
        # Compare a PR's tested merge tree or a main push whose old tip is HEAD's
        # first parent. A batched push, stale checkout, or missing history stays full.
        parent = subprocess.check_output(['git', 'rev-parse', 'HEAD^1']).decode().strip()
        actual = subprocess.check_output(['git', 'rev-parse', 'HEAD']).decode().strip()
        if parent == base and actual == head:
            return subprocess.check_output(['git', 'diff', '--raw', '--no-renames', '-z', base, head, '--'])
    except (OSError, subprocess.SubprocessError):
        pass  # Missing history is not evidence for skipping a check.
    return None


RUNNERS = {'linux': 'ubuntu-22.04', 'macos': 'macos-15', 'windows': 'windows-2025'}


def native_platforms(event, branch, scope='full', *, full=False):
    if event == 'workflow_dispatch' and scope != 'full':
        host = 'windows' if scope == 'windows-review-smoke' else scope
        if host not in RUNNERS:
            raise ValueError('Unknown native platform')
        return [host]
    if event == 'pull_request' and not full and not branch.startswith('release/'):
        return ['linux']
    return list(RUNNERS)


def native_checks_changed(diff):
    paths = changed_paths(diff)
    return paths is None or any(
        path in (b'.github/workflows/ci.yml', b'.github/workflows/ci-route.yml',
                 b'scripts/ci_route.py', b'apps/desktop/src-tauri/examples/review_smoke.rs')
        or path.startswith(b'apps/desktop/src-tauri/examples/review_smoke/')
        for path in paths)


def route(event, base, head, *, forced=False):
    if event == 'pull_request' and os.environ.get('GITHUB_HEAD_REF', '').startswith('release/'):
        return 'full'
    scope = diff_scope(tested_diff(event, base, head, forced=forced))
    # Keep main's release evidence and CodeQL coverage for code changes.
    if event == 'push' and scope in ('desktop-css', 'sdk-python'):
        return 'full'
    return scope


def docker_checks(diff):
    paths = changed_paths(diff)
    if paths is None:
        return True, True  # Unverified comparison: build the image and validate Compose.
    # The Dockerfile builds only the dial CLI, not Desktop web assets, the plugin SDK
    # or Markdown. Other workspace files may affect it even without a lockfile change.
    compose = False
    for path in paths:
        if path in (b'docker-compose.yml', b'docker-compose.sandbox.yml'):
            compose = True
        elif path == b'.github/workflows/docker.yml':
            return True, True
        elif path == b'Dockerfile.release' or path.startswith(b'.github/'):
            continue
        elif path_scope(path) == 'full':
            return True, True
    return False, compose


def check_results(route, results):
    # Require success for every selected job and an explicit skip for every other one.
    jobs = ('readme', 'logic', 'lint', 'archive', 'rust', 'behavior', 'cross')
    required = {'full': jobs, 'focused': ('behavior',), 'reused': ('behavior',),
                'desktop-css': ('readme', 'logic'), 'sdk-python': ('readme', 'logic'),
                'docs': ('readme',), 'readme': ('readme',)}
    return route in required and tuple(results) == tuple(
        'success' if job in required[route] else 'skipped' for job in jobs)


if __name__ == '__main__':
    if sys.argv[1:] == ['select']:
        print(route(os.environ['GITHUB_EVENT_NAME'], os.environ.get('BASE', ''), os.environ['GITHUB_SHA'],
                    forced=os.environ.get('PUSH_FORCED') != 'false'))
    elif sys.argv[1:] == ['native']:
        event = os.environ['GITHUB_EVENT_NAME']
        full = os.environ.get('FULL_CI') == 'true'
        if event == 'pull_request' and not full:
            full = native_checks_changed(tested_diff(event, os.environ.get('BASE', ''), os.environ['GITHUB_SHA']))
        hosts = native_platforms(event, os.environ.get('GITHUB_HEAD_REF', ''),
                                 os.environ.get('DISPATCH_SCOPE') or 'full', full=full)
        print(json.dumps([{'label': host, 'os': RUNNERS[host]} for host in hosts]))
    elif sys.argv[1:] == ['docker']:
        diff = tested_diff(os.environ['GITHUB_EVENT_NAME'], os.environ.get('BASE', ''), os.environ['GITHUB_SHA'],
                           forced=os.environ.get('PUSH_FORCED') != 'false')
        image, compose = docker_checks(diff)
        print(f'image={str(image).lower()}\ncompose={str(compose).lower()}')
    elif sys.argv[1:2] == ['result']:
        sys.exit(0 if check_results(sys.argv[2], sys.argv[3:]) else 1)
    else:
        sys.exit('usage: ci_route.py select | native | docker | result ROUTE README LOGIC LINT ARCHIVE RUST BEHAVIOR CROSS')
