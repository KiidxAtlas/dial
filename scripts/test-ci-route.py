import itertools
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest import mock

from ci_route import check_results, docker_checks, readme_only, route, tested_diff
import ci_reuse


class RouteTests(unittest.TestCase):
    def test_literal_paths_and_modes(self):
        def change(path, modes=b'100644 100644'):
            return b':' + modes + b' 1234567 7654321 M\0' + path + b'\0'
        readme = change(b'README.md')
        self.assertTrue(readme_only(readme + change(b'docs/images/readme/hero.png')))
        for path in (b'docs/rpc-schema.json', b'docs/README.md', b'.github/workflows/ci.yml',
                     b'README.md\n', b'docs/images/readme/x/y.png', b'docs/images/readme/x.svg'):
            self.assertFalse(readme_only(readme + change(path)), path)
        for modes in (b'100644 120000', b'100644 100755', b'160000 160000'):
            self.assertFalse(readme_only(change(b'README.md', modes)))
        for diff in (b'', b'\0', readme[:-1], readme + b'unexpected\0'):
            self.assertFalse(readme_only(diff))

    def test_docker_routes_source_context_and_compose_independently(self):
        def change(path):
            return b':100644 100644 1234567 7654321 M\0' + path + b'\0'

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
                self.assertEqual(route('push', base, docs), 'readme')
                self.assertEqual(docker_checks(tested_diff('push', base, docs)), (False, False))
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
        expected = {'full': ('success', 'success', 'success', 'success'),
                    'readme': ('success', 'skipped', 'skipped', 'skipped'),
                    'reused': ('skipped', 'skipped', 'success', 'skipped'),
                    'focused': ('skipped', 'skipped', 'success', 'skipped')}
        for selected in ('full', 'readme', 'focused', 'reused', ''):
            for results in itertools.product(('success', 'skipped', 'cancelled', 'failure'), repeat=4):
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
                job('Logic & contracts', 'Check the Desktop and CLI compatibility inventory',
                    'Run web and Python checks', 'Run Pillar 1 (contracts, lint, Rust workspace, web, Python)'),
                job('Rust tests (2/2)', 'Run Rust tests (2/2)'),
                job('Build check (cross targets)', 'Cross-check Linux CLI targets and slim build'),
                behavior('linux'), behavior('macos'), job('Behavior (windows)', 'Native windows checks deferred to main')]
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
