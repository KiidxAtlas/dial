"""Select lightweight CI for a verified README-only change to the tested tree."""
import os
import re
import subprocess
import sys


ASSET = re.compile(rb'docs/images/readme/[A-Za-z0-9_-]+\.png')


def readme_only(diff):
    # --raw --no-renames -z: alternating metadata and literal filenames. Both sides of a
    # rename must qualify. Reject mode changes, executable files, submodules and symlinks.
    fields = diff.split(b'\0')
    if not diff or fields.pop() or not fields or len(fields) % 2:
        return False
    for meta, path in zip(fields[::2], fields[1::2]):
        if path != b'README.md' and not ASSET.fullmatch(path):
            return False
        if not re.fullmatch(rb':(?:100644 100644|000000 100644|100644 000000) [0-9a-f]+ [0-9a-f]+ [AMD]', meta):
            return False
    return True


def tested_diff(event, base, head, *, forced=False):
    if (event not in ('pull_request', 'push') or (event == 'push' and forced)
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


def route(event, base, head, *, forced=False):
    diff = tested_diff(event, base, head, forced=forced)
    return 'readme' if diff is not None and readme_only(diff) else 'full'


def docker_checks(diff):
    if diff is None:
        return True, True  # Unverified comparison: build the image and validate Compose.
    if not diff:
        return False, False
    fields = diff.split(b'\0')
    if fields.pop() or len(fields) % 2:
        return True, True
    # The source Dockerfile copies the workspace. Assume any path could be an
    # input, excluding only known non-inputs; never rely on Cargo.lock changing.
    compose = False
    for meta, path in zip(fields[::2], fields[1::2]):
        if path in (b'docker-compose.yml', b'docker-compose.sandbox.yml'):
            compose = True
        elif path == b'.github/workflows/docker.yml':
            return True, True
        elif path == b'Dockerfile.release' or path.startswith(b'.github/'):
            continue
        elif not readme_only(b'\0'.join((meta, path, b''))):
            return True, True
    return False, compose


def check_results(route, results):
    expected = {'full': ('success', 'success', 'success', 'success'),
                'focused': ('skipped', 'skipped', 'success', 'skipped'),
                'reused': ('skipped', 'skipped', 'success', 'skipped'),
                'readme': ('success', 'skipped', 'skipped', 'skipped')}
    return route in expected and tuple(results) == expected[route]


if __name__ == '__main__':
    if sys.argv[1:] == ['select']:
        print(route(os.environ['GITHUB_EVENT_NAME'], os.environ.get('BASE', ''), os.environ['GITHUB_SHA'],
                    forced=os.environ.get('PUSH_FORCED') != 'false'))
    elif sys.argv[1:] == ['docker']:
        diff = tested_diff(os.environ['GITHUB_EVENT_NAME'], os.environ.get('BASE', ''), os.environ['GITHUB_SHA'],
                           forced=os.environ.get('PUSH_FORCED') != 'false')
        image, compose = docker_checks(diff)
        print(f'image={str(image).lower()}\ncompose={str(compose).lower()}')
    elif sys.argv[1:2] == ['result']:
        sys.exit(0 if check_results(sys.argv[2], sys.argv[3:]) else 1)
    else:
        sys.exit('usage: ci_route.py select | docker | result ROUTE README LOGIC BEHAVIOR CROSS')
