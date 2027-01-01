"""Offline checks for the Desktop publish job's tag and latest decision."""
from pathlib import Path
import subprocess
import sys
import unittest


class ReleasePolicyTests(unittest.TestCase):
    def decide(self, tag, *published):
        return subprocess.run(
            [sys.executable, str(Path(__file__).with_name("release-policy.py")), tag],
            input="\n".join(published), capture_output=True, text=True,
        )

    def test_stable_feed_only_advances(self):
        for tag, published, latest in [
            ("v0.3.4", [], "true"),
            ("v0.3.4", ["v1.0.0", "v0.3.3"], "false"),  # older build finished last
            ("v0.3.10", ["v0.3.9", "v1.0.0-rc.1", "nightly"], "true"),
            ("v0.3.10", ["v0.3.10"], "true"),  # retry
            ("v0.3.9", ["v0.3.10"], "false"),
        ]:
            with self.subTest(tag=tag, published=published):
                result = self.decide(tag, *published)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, f"latest={latest}\n")

    def test_prerelease_or_malformed_tag_cannot_publish(self):
        for tag in ["v1.0.0-rc.1", "v1.0.0+build", "v01.0.0", "v1.0", "1.0.0"]:
            with self.subTest(tag=tag):
                result = self.decide(tag)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")


    def test_release_workflow_covers_x64_and_arm64_for_all_desktop_platforms(self):
        workflow = (
            Path(__file__).resolve().parents[3]
            / ".github"
            / "workflows"
            / "desktop-release.yml"
        ).read_text()
        for target in [
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
            "x86_64-pc-windows-msvc",
            "aarch64-pc-windows-msvc",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
        ]:
            self.assertIn(target, workflow, f"missing release target {target}")

    def test_media_check_runs_the_release_build_step(self):
        workflows = Path(__file__).resolve().parents[3] / '.github/workflows'
        steps = []
        for name in ['desktop-release.yml', 'desktop-media.yml']:
            _, found, rest = (workflows / name).read_text().partition(
                '      - name: Build bundled media tools with Visual Studio\n')
            self.assertTrue(found, f'{name} has no Windows media step')
            steps.append(rest.split('\n\n', 1)[0].rstrip())
        self.assertIn('packaging/media/build.sh', steps[0])
        self.assertEqual(*steps)

    def test_desktop_release_does_not_replace_cli_latest(self):
        workflow = (Path(__file__).resolve().parents[3] / '.github/workflows/desktop-release.yml').read_text()
        self.assertIn('tag=desktop-v$tag', workflow)
        self.assertIn('--repo "$GITHUB_REPOSITORY" --draft=false --latest=false', workflow)
        self.assertNotIn('DESKTOP_RELEASE_TOKEN', workflow)
        config = (Path(__file__).resolve().parents[1] / 'src-tauri/tauri.conf.json').read_text()
        self.assertIn('https://dial.rootatlas.dev/desktop-update/latest.json', config)

    def test_desktop_version_is_decoupled_from_engine_workspace_version(self):
        import tomllib

        workflow = (Path(__file__).resolve().parents[3] / '.github/workflows/desktop-release.yml').read_text()
        self.assertIn('apps/desktop/src-tauri/Cargo.toml', workflow)
        self.assertIn('Cargo.lock', workflow)
        self.assertNotIn('["workspace"]["package"]["version"]', workflow)
        manifest = tomllib.loads((Path(__file__).resolve().parents[1] / 'src-tauri/Cargo.toml').read_text())
        self.assertIsInstance(manifest['package']['version'], str)

if __name__ == "__main__":
    unittest.main()
