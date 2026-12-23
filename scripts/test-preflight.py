import os
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import patch

import preflight as pf


class Preflight(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.cache = Path(tmp.name) / 'cache'
        self.cache.mkdir()

    def test_resume_and_fresh_failure(self):
        keys = {name: name for name in pf.STAGES}
        called = []
        failed = {'web', 'python'}

        def run(_, name):
            called.append(name)
            return name not in failed

        with patch.object(pf, 'fingerprints', return_value=keys), patch.object(pf, 'run_stage', run):
            with self.assertRaisesRegex(RuntimeError, 'python, web'):
                pf.schedule('', set(keys), self.cache)
            self.assertCountEqual(called, keys)
            failed.clear()
            called.clear()
            pf.schedule('', set(keys), self.cache)
            self.assertCountEqual(called, ['python', 'web', 'builds'])
            keys['rust'] = 'new'
            called.clear()
            pf.schedule('', set(keys), self.cache)
            self.assertEqual(called, ['rust', 'builds'])
            failed.add('contracts')
            called.clear()
            with self.assertRaisesRegex(RuntimeError, 'contracts'):
                pf.schedule('', set(keys), self.cache, fresh=True)
            self.assertEqual(called, ['contracts'])
            self.assertFalse(list(self.cache.iterdir()))

    def test_independent_suites_overlap(self):
        barrier = threading.Barrier(3, timeout=5)
        names = {'rust', 'web', 'python'}
        with patch.object(pf, 'fingerprints', return_value={n: n for n in names}), \
                patch.object(pf, 'run_stage', lambda *_: barrier.wait() >= 0):
            pf.schedule('', names, self.cache)

    def test_input_change_during_execution_cannot_publish(self):
        with patch.object(pf, 'fingerprints', side_effect=[{'rust': 'a'}, {'rust': 'b'}, {'rust': 'b'}]), \
                patch.object(pf, 'run_stage', return_value=True):
            with self.assertRaisesRegex(RuntimeError, 'inputs changed'):
                pf.schedule('', {'rust'}, self.cache)
        self.assertFalse((self.cache / 'rust').exists())

    def test_fixing_during_a_run_keeps_the_remaining_stages_running(self):
        keys = {name: name for name in pf.STAGES}
        called = []

        def run(_, name):
            called.append(name)
            if name == 'web':
                keys['web'] = 'edited'  # a failure being fixed while the run continues
                return False
            return True

        with patch.object(pf, 'fingerprints', lambda: dict(keys)), patch.object(pf, 'run_stage', run):
            keys_before = set(keys)
            keys['desktop'] = 'desktop'
            with self.assertRaisesRegex(RuntimeError, 'failed stages: web'):
                pf.schedule('', keys_before, self.cache)
        self.assertCountEqual(called, keys_before)
        self.assertFalse((self.cache / 'web').exists())
        self.assertTrue((self.cache / 'rust').exists())

    def test_stale_passing_stage_is_not_receipted_and_does_not_stop_the_run(self):
        keys = {name: name for name in pf.STAGES}
        called = []

        def run(_, name):
            called.append(name)
            if name == 'contracts':
                keys['contracts'] = 'edited'
            return True

        with patch.object(pf, 'fingerprints', lambda: dict(keys)), patch.object(pf, 'run_stage', run):
            with self.assertRaisesRegex(RuntimeError, 'inputs changed.*contracts'):
                pf.schedule('', set(keys), self.cache)
        self.assertCountEqual(called, keys)
        self.assertFalse((self.cache / 'contracts').exists())


    def test_real_git_inputs(self):
        # A pre-push hook can export an index or repository outside this fixture.
        environment = patch.dict(os.environ)
        environment.start()
        self.addCleanup(environment.stop)
        for key in ('GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_COMMON_DIR'):
            os.environ.pop(key, None)
        original = Path.cwd()
        self.addCleanup(os.chdir, original)
        os.chdir(self.cache.parent)
        subprocess.run(['git', 'init', '-q'], check=True)
        Path('source').write_text('a')
        pf.git('add', 'source')
        pf.git('-c', 'user.name=test', '-c', 'user.email=test@example.org', 'commit', '-qm', 'fixture')
        self.assertFalse(pf.changed('HEAD'))
        with patch.object(pf, 'version', return_value='tool'):
            before = pf.fingerprints()
            suite = Path('runtimes/python/test_example.py')
            suite.parent.mkdir(parents=True)
            suite.write_text('a')
            after = pf.fingerprints()
            self.assertEqual({n for n in before if after[n] != before[n]}, {'python'})
            pf.git('add', str(suite))
            Path('source').unlink()
            self.assertEqual(pf.changed('HEAD'), {'source', str(suite.as_posix())})
            changed = pf.fingerprints()
            self.assertTrue(all(changed[n] != after[n] for n in changed))
            with patch.dict(os.environ, RUSTFLAGS='-C debuginfo=1'):
                self.assertNotEqual(pf.fingerprints()['rust'], changed['rust'])

    def test_shared_inputs_are_not_just_python_tests(self):
        self.assertEqual(pf.affected('runtimes/python/dial_worker.py'), set(pf.STAGES))
        self.assertEqual(pf.development_checks('crates/dial-agent/src/lib.rs'), {'contracts', 'rust'})
        self.assertEqual(pf.development_checks('apps/desktop/src/App.vue'), {'web', 'desktop'})
        self.assertEqual(pf.development_checks('Cargo.lock'), set(pf.STAGES))


if __name__ == '__main__':
    unittest.main()
