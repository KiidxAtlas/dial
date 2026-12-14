"""Find completed PR checks that cover the exact tree checked out on main."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def command(*args):
    return subprocess.check_output(args, text=True, timeout=30).strip()


def api(path, *args):
    return json.loads(command('gh', 'api', *args, path))


def oid(value):
    return isinstance(value, str) and re.fullmatch(r'[0-9a-f]{40}', value)


def positive(value):
    return type(value) is int and value > 0


def matches_pull(pull, head, repo):
    return (pull.get('merged_at') and pull.get('merge_commit_sha') == head
            and (pull.get('base') or {}).get('ref') == 'main'
            and ((pull.get('head') or {}).get('repo') or {}).get('full_name') == repo
            and oid((pull.get('head') or {}).get('sha')) and positive(pull.get('number')))


def matches_run(run, head, repo):
    return (run.get('event') == 'pull_request' and run.get('head_sha') == head
            and (run.get('head_repository') or {}).get('full_name') == repo
            and run.get('status') == 'completed' and run.get('conclusion') == 'success'
            and positive(run.get('id')) and positive(run.get('run_attempt')))


def coverage(jobs):
    def passed(name, *steps):
        matching = [j for j in jobs if j.get('name') == name]
        if len(matching) != 1 or matching[0].get('conclusion') != 'success':
            return False
        successful = {s.get('name') for s in matching[0].get('steps', []) if s.get('conclusion') == 'success'}
        return all(step in successful for step in steps)

    def native(os_name):
        steps = [f'Verify CLI behavior ({os_name})', f'Verify Desktop behavior ({os_name})',
                 f'Review and restore through the native Desktop UI ({os_name})']
        if os_name != 'linux':
            steps.append(f'Check native CLI target ({os_name})')
        return passed(f'Behavior ({os_name})', *steps)

    if not (passed('CI result', 'Report and enforce selected checks', 'Upload tested PR tree')
            and passed('README links and screenshots', 'Check README links and screenshots')
            and passed('Web and Python', 'Check the Desktop and CLI compatibility inventory',
                       'Run web checks', 'Run Python checks')
            and passed('Lint and contracts', 'Check contracts and lint')
            and passed('Compile Rust tests', 'Archive workspace tests', 'Upload compiled tests', 'Run doctests')
            and all(passed(f'Rust tests ({i}/2)', f'Run archived tests ({i}/2)') for i in (1, 2))
            and passed('Build check (cross targets)', 'Cross-check Linux CLI targets and slim build')
            and native('linux')):
        return None
    return {platform: native(platform) for platform in ('macos', 'windows')}


def find(repo, base, head):
    try:
        return verified_coverage(repo, base, head)
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, AttributeError) as error:
        print(f'No reusable CI evidence ({type(error).__name__}); running checks on main.')
        return {}


def verified_coverage(repo, base, head):
    if not (oid(base) and oid(head) and command('git', 'rev-parse', 'HEAD') == head
            and command('git', 'rev-parse', 'HEAD^1') == base):
        return {}
    # Do not trust a PR-produced receipt when the merge itself changes how receipts
    # are produced or what the job names mean. The first rollout runs full CI.
    if command('git', 'diff', '--name-only', base, head, '--', '.github/workflows',
               'scripts/ci_route.py', 'scripts/ci_reuse.py'):
        return {}
    # These inputs invalidate Rust cache keys. Only main jobs can refresh the
    # shared caches, so run them instead of reusing results on these pushes.
    if command('git', 'diff', '--name-only', '--no-renames', base, head, '--',
               ':(glob)**/Cargo.lock', ':(glob)**/Cargo.toml', '.cargo',
               'rust-toolchain', 'rust-toolchain.toml'):
        print('Rust build inputs changed; running main CI to refresh caches.')
        return {}
    tree = command('git', 'rev-parse', 'HEAD^{tree}')
    pulls = api(f'repos/{repo}/commits/{head}/pulls')
    matches = [p for p in pulls if matches_pull(p, head, repo)]
    if len(matches) != 1:
        return {}
    pull = matches[0]
    pr_head = pull['head']['sha']
    runs = api(f'repos/{repo}/actions/workflows/ci.yml/runs?event=pull_request&head_sha={pr_head}&per_page=10')
    run = next((r for r in runs['workflow_runs'] if matches_run(r, pr_head, repo)), None)
    if not run:
        return {}
    run_id, attempt = run['id'], run['run_attempt']
    pages = api(f'repos/{repo}/actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100', '--paginate', '--slurp')
    checked = coverage([job for page in pages for job in page['jobs']])
    if checked is None:
        return {}
    with tempfile.TemporaryDirectory() as directory:
        command('gh', 'run', 'download', str(run_id), '-R', repo, '-n', f'ci-tested-tree-attempt-{attempt}', '-D', directory)
        proof = Path(directory, 'ci-tested-tree.txt').read_text(encoding='ascii').splitlines()
    # GitHub can drop the synthetic merge ref as soon as the PR is closed.
    # Its successful result job records the commit, ordered parents and tree at checkout.
    if (len(proof) != 4 or proof[0] != str(pull['number']) or not oid(proof[1])
            or proof[2] != f'{base} {pr_head}' or proof[3] != tree):
        return {}
    return {'run': run_id, **checked}


if __name__ == '__main__':
    result = find(os.environ['GITHUB_REPOSITORY'], os.environ['BASE'], os.environ['GITHUB_SHA'])
    with open(os.environ['GITHUB_OUTPUT'], 'a', encoding='utf-8') as output:
        for key, value in result.items():
            print(f'{key}={str(value).lower()}', file=output)
