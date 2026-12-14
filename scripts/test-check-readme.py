from pathlib import Path
import runpy
import tempfile
import unittest

from PIL import Image

check = runpy.run_path(str(Path(__file__).with_name('check-readme.py')))['check']


class ReadmeTests(unittest.TestCase):
    def test_docs_links_are_relative_to_document(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / 'README.md').write_text('# Home')
            (root / 'docs').mkdir()
            page = root / 'docs/guide.md'
            page.write_text('[home](../README.md)')
            check(root)
            page.write_text('[missing](README.md)')
            with self.assertRaises(ValueError):
                check(root)

    def test_links_anchors_images_and_code_examples(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            readme = root / 'README.md'
            image = root / 'docs/images/readme/demo.png'
            image.parent.mkdir(parents=True)
            Image.new('RGB', (2, 2)).save(image)
            good = '# Getting started\n\n[one](#getting-started)\n\n<img src="docs/images/readme/demo.png">\n\n```\n[x](not-a-link)\n```\n'
            readme.write_text(good)
            check(root)
            for broken in ('[x](#missing)', '[x](missing.txt)', '<img src="missing.png">'):
                readme.write_text(good + '\n' + broken)
                with self.assertRaises(ValueError):
                    check(root)
            readme.write_text(good)
            image.write_bytes(b'not a PNG')
            with self.assertRaises(OSError):
                check(root)


if __name__ == '__main__':
    unittest.main()
