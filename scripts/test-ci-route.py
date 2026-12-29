import itertools
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

from ci_route import check_results, diff_scope, docker_checks, native_checks_changed, native_platforms, route, tested_diff
import ci_reuse


def change(path, modes=b'100644 100644'):
    return b':' + modes + b' 1234567 7654321 M\0' + path + b'\0'


class RouteTests(unittest.TestCase):
    def test_native_check_edits_require_all_hosts(self):
        ordinary = change(b'apps/desktop/src/app.ts')
        self.assertFalse(native_checks_changed(ordinary))
        self.assertTrue(native_checks_changed(None))
        for path in (b'.github/workflows/ci.yml', b'.github/workflows/ci-route.yml', b'scripts/ci_route.py',
                     b'apps/desktop/src-tauri/examples/review_smoke.rs',
                     b'apps/desktop/src-tauri/examples/review_smoke/drive.js'):
            self.assertTrue(native_checks_changed(ordinary + change(path)), path)

    def test_native_platforms(self):
        all_hosts = ['linux', 'macos', 'windows']
        for branch in ('release/0.4.14', 'release/next'):
            self.assertEqual(native_platforms('pull_request', branch), all_hosts)
        self.assertEqual(native_platforms('pull_request', 'fix/release/next'), ['linux'])
        self.assertEqual(native_platforms('pull_request', 'feature', full=True), all_hosts)
        self.assertEqual(native_platforms('push', 'main'), all_hosts)
        self.assertEqual(native_platforms('workflow_dispatch', '', 'full'), all_hosts)
        for host in all_hosts:
            self.assertEqual(native_platforms('workflow_dispatch', '', host), [host])
        self.assertEqual(native_platforms('workflow_dispatch', '', 'windows-review-smoke'), ['windows'])
        with self.assertRaises(ValueError):
            native_platforms('workflow_dispatch', '', 'unknown')

    def test_literal_paths_and_modes(self):
        readme = change(b'README.md')
        self.assertEqual(diff_scope(readme + change(b'docs/images/readme/hero.png')), 'readme')
        self.assertEqual(diff_scope(change(b'.github/workflows/ci.yml')), 'full')
        for path in (b'docs/rpc-schema.json', b'docs/benchmarks.md',
                     b'CHANGELOG.md', b'docs/subdir/index.md', b'packages/sdk-python/pyproject.toml',
                     b'apps/desktop/src/app.ts', b'apps/desktop/src-tauri/style.css',
                     b'packages/viewers/src/viewer-chrome.css', b'packages/sdk-python/setup.py',
                     b'README.md\n', b'docs/images/readme/x/y.png', b'docs/images/readme/x.svg'):
            self.assertEqual(diff_scope(readme + change(path)), 'full', path)
            self.assertEqual(docker_checks(change(path)), (True, True), path)
        for modes in (b'100644 120000', b'100644 100755', b'160000 160000'):
            diff = change(b'README.md', modes)
            self.assertEqual(diff_scope(diff), 'full')
            self.assertEqual(docker_checks(diff), (True, True))
        for diff in (None, b'', b'\0', readme[:-1], readme + b'unexpected\0'):
            self.assertEqual(diff_scope(diff), 'full')

    def test_lightweight_routes_are_disjoint_except_readme_and_docs(self):
        docs = change(b'docs/README.md') + change(b'docs/quickstart.md')
        css = change(b'apps/desktop/src/styles.css') + change(b'apps/desktop/src/components/settings/settings.css')
        sdk = change(b'packages/sdk-python/tests/test_dial_sdk.py') + change(b'packages/sdk-python/dial_sdk/__init__.py')
        for diff, selected in ((docs, 'docs'), (docs + change(b'README.md'), 'docs'),
                               (css, 'desktop-css'), (sdk, 'sdk-python')):
            self.assertEqual(diff_scope(diff), selected)
            self.assertEqual(docker_checks(diff), (False, False))
            self.assertEqual(docker_checks(diff + change(b'docker-compose.yml')), (False, True))
            self.assertEqual(diff_scope(diff + change(b'Cargo.toml')), 'full')
        for mixed in (docs + css, css + sdk, sdk + docs, css + change(b'README.md')):
            self.assertEqual(diff_scope(mixed), 'full')
        for diff, scope in ((css, 'desktop-css'), (sdk, 'sdk-python')):
            with mock.patch('ci_route.tested_diff', return_value=diff):
                # CI sets GITHUB_HEAD_REF to the real branch, which changes the route on release PRs.
                with mock.patch.dict(os.environ, {'GITHUB_HEAD_REF': 'feature'}):
                    self.assertEqual(route('pull_request', '', ''), scope)
                    self.assertEqual(route('push', '', ''), 'full')
                with mock.patch.dict(os.environ, {'GITHUB_HEAD_REF': 'release/next'}):
                    self.assertEqual(route('pull_request', '', ''), 'full')

    def test_docker_routes_source_context_and_compose_independently(self):
        compose = change(b'docker-compose.sandbox.yml')
        self.assertEqual(docker_checks(compose), (False, True))
        self.assertEqual(docker_checks(compose + change(b'README.md')), (False, True))
        self.assertEqual(docker_checks(change(b'Dockerfile.release')), (False, False))
        for path in (b'crates/dial-core/src/lib.rs', b'Cargo.toml', b'Cargo.lock', b'.cargo/config.toml',
                     b'.dockerignore', b'Dockerfile', b'.github/workflows/docker.yml', b'runtimes/python/worker.py'):
            with self.subTest(path=path):
                self.assertEqual(docker_checks(change(path)), (True, True))
                self.assertEqual(docker_checks(compose + change(path)), (True, True))
        for diff in (None, b'incomplete', b'\0'):
            self.assertEqual(docker_checks(diff), (True, True))

    @mock.patch.dict(os.environ, {'FULL_CI': 'false', 'GITHUB_HEAD_REF': 'feature'})
    def test_actual_git_comparison_and_event_defaults(self):
        cwd = Path.cwd()
        with tempfile.TemporaryDirectory() as tmp:
            os.chdir(tmp)
            try:
                def git(*args):
                    return subprocess.check_output(['git', '-c', 'user.name=fixture', '-c', 'user.email=test@example.invalid',
                                                    '-c', 'commit.gpgsign=false', *args], text=True).strip()
                git('init', '-q')
                Path('src.rs').write_text('fn main() {}\n')
                git('add', '.')
                git('commit', '-qm', 'base')
                base = git('rev-parse', 'HEAD')
                Path('README.md').write_text('# Intro\n')
                git('add', '.')
                git('commit', '-qm', 'docs')
                docs = git('rev-parse', 'HEAD')
                self.assertEqual(route('pull_request', base, docs), 'readme')
                with mock.patch.dict(os.environ, {'GITHUB_HEAD_REF': 'release/0.4.14'}):
                    self.assertEqual(route('pull_request', base, docs), 'full')
                self.assertEqual(route('push', base, docs), 'readme')
                self.assertEqual(docker_checks(tested_diff('push', base, docs)), (False, False))
                with mock.patch.dict(os.environ, {'FULL_CI': 'true'}):
                    self.assertEqual(route('pull_request', base, docs), 'full')
                    self.assertEqual(docker_checks(tested_diff('pull_request', base, docs)), (True, True))
                self.assertEqual(docker_checks(tested_diff('push', base, docs, forced=True)), (True, True))
                self.assertEqual(docker_checks(tested_diff('push', docs, base)), (True, True))
                self.assertEqual(route('push', base, docs, forced=True), 'full')
                for event in ('workflow_dispatch', 'merge_group', 'schedule'):
                    self.assertEqual(route(event, base, docs), 'full')
                for event in ('pull_request', 'push'):
                    self.assertEqual(route(event, '', docs), 'full')
                    self.assertEqual(route(event, '0' * 40, docs), 'full')
                    self.assertEqual(route(event, docs, base), 'full')
                Path('README.md').write_text('# New intro\n')
                git('commit', '-qam', 'more docs')
                more_docs = git('rev-parse', 'HEAD')
                self.assertEqual(route('push', docs, more_docs), 'readme')
                self.assertEqual(route('push', base, more_docs), 'full')
                Path('docs/images/readme').mkdir(parents=True)
                git('mv', 'src.rs', 'docs/images/readme/moved.png')
                git('commit', '-qm', 'move code')
                for event in ('pull_request', 'push'):
                    self.assertEqual(route(event, more_docs, git('rev-parse', 'HEAD')), 'full')
                    self.assertEqual(docker_checks(tested_diff(event, more_docs, git('rev-parse', 'HEAD'))),
                                     (True, True))  # A source file renamed into the docs still triggers the build.
            finally:
                os.chdir(cwd)

    def test_only_exact_result_vectors_pass(self):
        ok, skip = 'success', 'skipped'
        expected = {'full': (ok,) * 7,
                    'readme': (ok,) + (skip,) * 6,
                    'docs': (ok,) + (skip,) * 6,
                    'desktop-css': (ok, ok) + (skip,) * 5,
                    'sdk-python': (ok, ok) + (skip,) * 5,
                    'reused': (skip,) * 5 + (ok, skip),
                    'focused': (skip,) * 5 + (ok, skip)}
        for selected in (*expected, ''):
            for results in itertools.product((ok, skip, 'cancelled', 'failure'), repeat=7):
                self.assertEqual(check_results(selected, results), expected.get(selected) == results)


class ReuseTests(unittest.TestCase):
    def test_exact_tree_and_real_steps_are_required(self):
        base, head, pr_head, merge, tree = (n * 40 for n in 'abcde')
        repo = 'owner/dial'
        pull = {'number': 8, 'merged_at': 'now', 'merge_commit_sha': head,
                'base': {'ref': 'main'}, 'head': {'repo': {'full_name': repo}, 'sha': pr_head}}
        run = {'id': 123, 'run_attempt': 2, 'event': 'pull_request', 'head_sha': pr_head,
               'head_repository': {'full_name': repo}, 'status': 'completed', 'conclusion': 'success'}

        def job(name, *steps):
            return {'name': name, 'conclusion': 'success',
                    'steps': [{'name': step, 'conclusion': 'success'} for step in steps]}

        def behavior(platform):
            return job(f'Behavior ({platform})', f'Verify CLI behavior ({platform})',
                       f'Verify Desktop behavior ({platform})',
                       f'Review and restore through the native Desktop UI ({platform})',
                       f'Check native CLI target ({platform})')

        jobs = [job('CI result', 'Report and enforce selected checks', 'Upload tested PR tree'),
                job('README links and screenshots', 'Check README links and screenshots'),
                job('Web and Python', 'Check the Desktop and CLI compatibility inventory',
                    'Run web checks', 'Run Python checks'),
                job('Lint and contracts', 'Check contracts and lint'),
                job('Compile Rust tests', 'Archive workspace tests', 'Upload compiled tests', 'Run doctests'),
                job('Rust tests (1/2)', 'Run archived tests (1/2)'),
                job('Rust tests (2/2)', 'Run archived tests (2/2)'),
                job('Build check (cross targets)', 'Cross-check Linux CLI targets and slim build'),
                behavior('linux'), behavior('macos'), job('Behavior (windows)', 'Native windows checks deferred to main')]
        complete = jobs[:-1] + [behavior('windows')]
        self.assertEqual(ci_reuse.coverage(complete), {'macos': True, 'windows': True})
        self.assertEqual(ci_reuse.coverage(jobs[:-1]), {'macos': True, 'windows': False})
        for missing in jobs:
            if missing['name'] not in ('Behavior (windows)', 'Behavior (macos)'):
                with self.subTest(missing=missing['name']):
                    self.assertIsNone(ci_reuse.coverage([j for j in jobs if j != missing]))
        for case in ('verified', 'stale parent', 'workflow changed', 'cache inputs changed', 'wrong PR', 'fork', 'wrong run',
                     'failed run', 'missing tests', 'missing second test partition', 'wrong receipt tree',
                     'wrong receipt PR', 'wrong commit parents', 'expired receipt'):
            with self.subTest(case=case):
                def command(*args):
                    if args[:3] == ('git', 'rev-parse', 'HEAD'):
                        return head
                    if args[:3] == ('git', 'rev-parse', 'HEAD^1'):
                        return '0' * 40 if case == 'stale parent' else base
                    if args[:2] == ('git', 'diff'):
                        if case == 'workflow changed' and '.github/workflows' in args:
                            return '.github/workflows/ci.yml'
                        if case == 'cache inputs changed' and ':(glob)**/Cargo.toml' in args:
                            return 'crates/dial-core/Cargo.toml'
                        return ''
                    if args == ('git', 'rev-parse', 'HEAD^{tree}'):
                        return tree
                    self.assertEqual(args[:-1], ('gh', 'run', 'download', '123', '-R', repo,
                                                 '-n', 'ci-tested-tree-attempt-2', '-D'))
                    if case != 'expired receipt':
                        receipt_pr = 99 if case == 'wrong receipt PR' else 8
                        receipt_tree = '0' * 40 if case == 'wrong receipt tree' else tree
                        receipt_base = head if case == 'wrong commit parents' else base
                        Path(args[-1], 'ci-tested-tree.txt').write_text(
                            f'{receipt_pr}\n{merge}\n{receipt_base} {pr_head}\n{receipt_tree}\n')

                responses = {
                    f'repos/{repo}/commits/{head}/pulls': [{**pull, **(
                        {'merge_commit_sha': base} if case == 'wrong PR' else
                        {'head': {'sha': pr_head, 'repo': {'full_name': 'fork/dial'}}} if case == 'fork' else {})}],
                    f'repos/{repo}/actions/workflows/ci.yml/runs?event=pull_request&head_sha={pr_head}&per_page=10': {
                        'workflow_runs': [{**run, **({'conclusion': 'failure'} if case == 'failed run' else
                                                      {'event': 'workflow_dispatch'} if case == 'wrong run' else {})}]},
                    f'repos/{repo}/actions/runs/123/attempts/2/jobs?per_page=100': [
                        {'jobs': jobs[:4] if case == 'missing tests' else
                                 [j for j in jobs if j['name'] != 'Rust tests (2/2)']
                                 if case == 'missing second test partition' else jobs}],
                }
                with mock.patch.object(ci_reuse, 'command', command), \
                        mock.patch.object(ci_reuse, 'api', lambda path, *_: responses[path]):
                    self.assertEqual(ci_reuse.find(repo, base, head),
                                     {'run': 123, 'macos': True, 'windows': False} if case == 'verified' else {})



if __name__ == '__main__':
    unittest.main()
