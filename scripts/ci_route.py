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


def route(event, base, head, *, forced=False):
    if (event not in ('pull_request', 'push') or (event == 'push' and forced)
            or not all(re.fullmatch(r'[0-9a-f]{40}', ref) for ref in (base, head))):
        return 'full'
    try:
        # Compare a PR's tested merge tree or a main push whose old tip is HEAD's
        # first parent. A batched push, stale checkout, or missing history stays full.
        parent = subprocess.check_output(['git', 'rev-parse', 'HEAD^1']).decode().strip()
        actual = subprocess.check_output(['git', 'rev-parse', 'HEAD']).decode().strip()
        if parent == base and actual == head:
            diff = subprocess.check_output(['git', 'diff', '--raw', '--no-renames', '-z', base, head, '--'])
            if readme_only(diff):
                return 'readme'
    except subprocess.CalledProcessError:
        pass  # Missing history is not evidence that the change is only documentation.
    return 'full'


def check_results(route, results):
    expected = {'full': ('success', 'success', 'success', 'success'),
                'focused': ('skipped', 'skipped', 'success', 'skipped'),
                'readme': ('success', 'skipped', 'skipped', 'skipped')}
    return route in expected and tuple(results) == expected[route]


if __name__ == '__main__':
    if sys.argv[1:] == ['select']:
        print(route(os.environ['GITHUB_EVENT_NAME'], os.environ.get('BASE', ''), os.environ['GITHUB_SHA'],
                    forced=os.environ.get('PUSH_FORCED') != 'false'))
    elif sys.argv[1:2] == ['result']:
        sys.exit(0 if check_results(sys.argv[2], sys.argv[3:]) else 1)
    else:
        sys.exit('usage: ci_route.py select | result ROUTE README LOGIC BEHAVIOR CROSS')
