"""Validate local links and decode README screenshots without contacting external sites."""
import re
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

from markdown_it import MarkdownIt
from PIL import Image
from ci_route import path_scope


class Links(HTMLParser):
    def __init__(self):
        super().__init__()
        self.refs = []
        self.ids = set()

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if 'id' in attrs:
            self.ids.add(attrs['id'])
        key = {'img': 'src', 'a': 'href'}.get(tag)
        if key and key in attrs:
            self.refs.append(attrs[key])


def check_links(root, document):
    links = Links()
    parser = MarkdownIt('commonmark').enable('table')
    tokens = parser.parse(document.read_text(encoding='utf8'))
    links.feed(parser.renderer.render(tokens, parser.options, {}))
    for i, token in enumerate(tokens):
        if token.type == 'heading_open':
            text = ''.join(t.content for t in tokens[i + 1].children if t.type in ('text', 'code_inline'))
            slug = re.sub(r'[^\w -]', '', text.lower()).replace(' ', '-')
            candidate = slug
            suffix = 0
            while candidate in links.ids:
                suffix += 1
                candidate = f'{slug}-{suffix}'
            links.ids.add(candidate)
    for ref in set(links.refs):
        url = urlsplit(ref)
        if url.scheme or url.netloc:
            continue
        path = (document.parent / unquote(url.path)).resolve()
        if not path.is_relative_to(root) or not path.exists():
            raise ValueError(f'broken local {document.relative_to(root)} reference: {ref}')
        if (not url.path or path == document) and url.fragment and unquote(url.fragment) not in links.ids:
            raise ValueError(f'missing {document.relative_to(root)} heading: {ref}')


def check(root):
    check_links(root, root / 'README.md')
    for document in sorted((root / 'docs').glob('*.md')):
        if path_scope(document.relative_to(root).as_posix().encode()) == 'docs':
            check_links(root, document)
    images = list((root / 'docs/images/readme').glob('*.png'))
    for path in images:
        with Image.open(path, formats=['PNG']) as image:
            image.verify()
        with Image.open(path, formats=['PNG']) as image:
            image.load()
    print(f'Checked local README references and decoded {len(images)} PNGs.')


if __name__ == '__main__':
    check(Path.cwd().resolve())
