import itertools
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from ci_route import check_results, readme_only, route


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
            finally:
                os.chdir(cwd)

    def test_only_exact_result_vectors_pass(self):
        expected = {'full': ('success', 'success', 'success', 'success'),
                    'readme': ('success', 'skipped', 'skipped', 'skipped'),
                    'focused': ('skipped', 'skipped', 'success', 'skipped')}
        for selected in ('full', 'readme', 'focused', ''):
            for results in itertools.product(('success', 'skipped', 'cancelled', 'failure'), repeat=4):
                self.assertEqual(check_results(selected, results), expected.get(selected) == results)


if __name__ == '__main__':
    unittest.main()
