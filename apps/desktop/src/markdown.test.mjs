import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'vite';
import { computed, ref, watch } from 'vue';

// Load the same TypeScript module and dependencies the desktop webview uses.
async function withMarkdown(run) {
  const vite = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, hmr: false, watch: null },
  });
  try {
    await run(await vite.ssrLoadModule('/src/markdown.ts'), await vite.ssrLoadModule('/src/appearance.ts'));
  } finally {
    await vite.close();
  }
}

function waitForGrammars(version, count = 1) {
  if (version.value >= count) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const stop = watch(version, value => {
      if (value < count) return;
      clearTimeout(timeout);
      stop();
      resolve();
    });
    const timeout = setTimeout(() => {
      stop();
      reject(new Error(`expected ${count} loaded grammars, got ${version.value}`));
    }, 3000);
  });
}

test('a closed rich fence renders in a live reply; partial cards wait without exposing code', () =>
  withMarkdown(async ({ renderMarkdown, renderMarkdownParts, highlighterVersion }, { appearance }) => {
    for (const [language, body, marker] of [
      ['mermaid', 'flowchart LR\n  A --> B', 'class="reply-diagram"'],
      ['dial-app', '{"title":"Choices","kind":"compare","tabs":[{"label":"A","text":"One"},{"label":"B","text":"Two"}]}', 'class="reply-app"'],
    ]) {
      for (const fence of ['```', '~~~~']) {
        const partial = `${fence}${language}\n${body}\n`;
        for (const fragment of [partial, partial + fence.slice(1)]) {
          const html = renderMarkdown(fragment, true);
          assert.ok(html.includes(marker));
          assert.match(html, /aria-busy="true"/);
          assert.match(html, /role="status"/);
          assert.doesNotMatch(html, /<pre|flowchart LR|Choices/);
        }
        const closed = partial + fence;
        assert.ok(renderMarkdown(closed, true).includes(marker), `${language} should render at its closing fence`);
        assert.equal(renderMarkdown(closed, true), renderMarkdown(closed));
        const parts = renderMarkdownParts(closed + '\n\nNext paragraph', true);
        assert.deepEqual(parts, [renderMarkdown(closed), '<p>Next paragraph</p>\n']);
        const pref = language === 'mermaid' ? 'diagrams' : 'cards';
        appearance[pref] = false;
        assert.ok(!renderMarkdown(closed, true).includes(marker));
        assert.match(renderMarkdown(partial, true), /<pre/);
        appearance[pref] = true;
      }
    }
    // Updating ordinary prose after a list/table must leave that fragment unchanged. Reference
    // definitions still apply to earlier blocks despite the independent DOM fragments.
    const source = 'See [guide][ref].\n\n- first\n- second\n\n';
    const partial = renderMarkdownParts(source + 'Next', true);
    const longer = renderMarkdownParts(source + 'Next sentence.', true);
    assert.equal(longer.length, 3);
    assert.deepEqual(partial.slice(0, -1), longer.slice(0, -1));
    assert.match(longer[1], /<ul>[\s\S]*<\/ul>/);
    assert.match(renderMarkdownParts(source + '[ref]: https://example.org', true)[0], /href="https:\/\/example.org"/);
    // Oversized code blocks bypass Shiki and still render safely escaped plain HTML.
    const huge = `<script>${'x'.repeat(130 * 1024)}</script>`;
    const rendered = renderMarkdown(`\`\`\`ts\n${huge}\n\`\`\``);
    assert.ok(rendered.includes('<pre class="plain"><code>'));
    assert.ok(!rendered.includes('<script>'));

    // Recording timelines cite the staged frame path verbatim so the viewer opens that file.
    const framePath = '.dial-attachments-test/1-clip.mp4.frame-01.jpg';
    const timeline = renderMarkdown(`- Requested ~0.667 s: \`${framePath}\``);
    const [, viewerPath] = timeline.match(/<a\b[^>]*\bdata-image-path="([^"]*)"/) ?? [];
    assert.equal(viewerPath, framePath);
    await waitForGrammars(highlighterVersion); // Let the dial-app's JSON grammar finish before closing Vite.
  }));

test('incremental Markdown matches full rendering across chunk boundaries and replacements', () =>
  withMarkdown(async ({ createMarkdownStream, renderMarkdownParts, highlighterVersion }, { appearance }) => {
    const mixed = [
      'Intro with an **emphasis**, an image `out.png` and [a link](https://example.org).',
      '- list\n  - nested\n\n    continued\n\n- another item',
      'Paragraph after the list.',
      '> quote\n>\n> - nested list\n>   - more\nlazy continuation',
      'A paragraph barrier.',
      'Setext heading\n==============\n\n## ATX heading',
      '| a | b |\n| - | - |\n| 1 | 2 |',
      'The latest result is below.\n \t\n    indented code',
      '```ts\nconst s = "<&>";\n```',
      'Paragraph after the fence.',
      '~~~python\nprint("ok")\n~~~',
      '```mermaid\nflowchart LR\n  A --> B\n```',
      '```dial-app\n{"title":"Choices"}\n```',
      '<div>\nHTML stays literal.\n</div>',
      'Last paragraph.',
    ].join('\n\n');
    const examples = [
      ['mixed', mixed, 1],
      ['CRLF and bare CR', mixed.replaceAll('\n\n', '\r\n\r'), 1],
      ['late reference definitions', 'See [guide][ref] and [example].\n\n> [example]\n\nMore text.\n\n[ref]:\n https://example.org/guide\n\n[example]: /example', 1],
      ['multiline reference label', 'See [a b].\n\nAnother paragraph.\n\n[a\nb]: /example', 1],
      ['long mixed stream', Array(30).fill(mixed).join('\n\n'), 71],
    ];

    for (const [name, document, stride] of examples) {
      const render = createMarkdownStream();
      for (let end = 0; ; end = Math.min(end + stride, document.length)) {
        const prefix = document.slice(0, end);
        assert.deepEqual(render(prefix, true), renderMarkdownParts(prefix, true), `${name}, prefix ${end}`);
        if (end === document.length) break;
      }
      const replacement = 'Replacement.\n\n```js\nunfinished';
      for (const [text, streaming] of [[replacement, true], [replacement, false], [document, true]]) {
        assert.deepEqual(render(text, streaming), renderMarkdownParts(text, streaming), `${name}, replace/finalize`);
      }
    }

    const render = createMarkdownStream();
    const completed = mixed + '\n\n';
    assert.deepEqual(render(completed, true), renderMarkdownParts(completed, true));
    const old = appearance.diagrams;
    try {
      appearance.diagrams = !old;
      assert.deepEqual(render(completed + 'Appended.', true), renderMarkdownParts(completed + 'Appended.', true));
    } finally {
      appearance.diagrams = old;
    }
    await waitForGrammars(highlighterVersion, 4); // TS, Python, JSON and the finalized JS fence.
  }));

test('known aliases upgrade plain code only when their grammar is loaded', () =>
  withMarkdown(async ({ createMarkdownStream, codeSurface, highlighterVersion }) => {
    const render = createMarkdownStream();
    const source = '```ts\nconst value: string = "<&>";\n```\n\nDone.\n\n';
    const first = render(source, true);
    assert.equal(highlighterVersion.value, 0);
    assert.match(first[0], /class="plain"><code>.*&#60;&#38;&#62;/);
    assert.equal(codeSurface('<&>', 'unrecognized'), '<pre class="plain"><code>&#60;&#38;&#62;</code></pre>');
    await waitForGrammars(highlighterVersion);
    assert.match(render(source, true)[0], /class="shiki /);
    const code = 'def echo(word): return word';
    assert.match(codeSurface(code, 'py'), /class="plain"/);
    await waitForGrammars(highlighterVersion, 2);
    assert.match(codeSurface(code, 'python'), /class="shiki /);
  }));

test('only consumers waiting on a loaded grammar rerender, including a cached stream prefix', () =>
  withMarkdown(async ({ createMarkdownStream, codeSurface, highlighterVersion, renderMarkdownParts }) => {
    const prose = createMarkdownStream();
    const plain = computed(() => prose('Just text.'));
    const original = plain.value;
    const render = createMarkdownStream();
    const source = ref('```ts\nconst answer = 42;\n```\n\nDone.\n\n');
    const parts = computed(() => render(source.value, true));
    assert.match(parts.value[0], /class="plain"/);
    source.value += 'More.\n\n'; // Reuse and extend the prefix before the grammar resolves.
    assert.match(parts.value[0], /class="plain"/);
    await waitForGrammars(highlighterVersion);
    assert.match(parts.value[0], /class="shiki /);
    assert.deepEqual(parts.value, renderMarkdownParts(source.value, true));
    const upgraded = parts.value;
    assert.strictEqual(plain.value, original);
    const code = computed(() => codeSurface('print(42)', 'py'));
    assert.match(code.value, /class="plain"/);
    await waitForGrammars(highlighterVersion, 2);
    assert.match(code.value, /class="shiki /);
    assert.strictEqual(parts.value, upgraded);
  }));

test('local file links keep their full target instead of falling back to a bare image name', () =>
  withMarkdown(({ renderMarkdown }) => {
    const url = 'file:///Users/me/app/.tmp/after/empty-dark.png';
    const html = renderMarkdown(`[empty-dark.png](${url})`);
    assert.match(html, new RegExp(`<a href="${url}">empty-dark\\.png</a>`));
    assert.doesNotMatch(html, /data-image-path=/);
    assert.match(renderMarkdown('[local](file://localhost/Users/me/app/notes.md)'), /<a href="file:\/\/localhost\/Users\/me\/app\/notes\.md">local<\/a>/);
    assert.doesNotMatch(renderMarkdown('[remote](file://server/share/a.png)'), /<a href="file:\/\//);
  }));

test('image paths inside formatted links stay in the original link, with neighbors still clickable', () =>
  withMarkdown(({ renderMarkdown }) => {
    const html = renderMarkdown('before.png [**in.png** and `also.png`](https://example.org) `after.png`');
    assert.match(html, /<a href="https:\/\/example.org"><strong>in.png<\/strong> and <code>also.png<\/code><\/a>/);
    assert.deepEqual([...html.matchAll(/data-image-path="([^"]+)"/g)].map(m => m[1]), ['before.png', 'after.png']);
  }));


test('inline image paths allow filename spaces but not whitespace in directories or non-images', () =>
  withMarkdown(({ renderMarkdown }) => {
    for (const path of ['a.png', './images/a sunset.jpeg', '~/folder/one.webp']) {
      assert.match(renderMarkdown('`' + path + '`'), /data-image-path=/);
    }
    for (const path of ['bad dir/a.png', 'https://example.org/a.png', '!/'.repeat(2000) + 'not-an-image']) {
      assert.doesNotMatch(renderMarkdown('`' + path + '`'), /data-image-path=/);
    }
  }));

test('files, folders, addresses and local images an answer names can be opened', () =>
  withMarkdown(({ renderMarkdown }) => {
    const hrefs = text => [...renderMarkdown(text).matchAll(/<a href="([^"]*)"/g)].map(m => m[1]);
    for (const [text, want] of [
      ['`src/app.ts:12`', ['src/app.ts#L12']],
      ['`src/components/`', ['src/components/']],
      ['`https://example.org/a`', ['https://example.org/a']],
      ['`localhost:5173`', ['http://localhost:5173']],
      ['Edit src/app.ts:12 and README.md.', ['src/app.ts#L12', 'README.md']],
      ['main.rs:12 fails, see main.rs', ['main.rs#L12', 'main.rs']],
      ['example.com and https://example.org/main.rs', ['http://example.com', 'https://example.org/main.rs']],
      ['[`src/app.ts`](https://example.org)', ['https://example.org']],
      ['`npm run build` and `foo.bar()` in Node.js', []],
    ]) assert.deepEqual(hrefs(text), want, text);
    assert.doesNotMatch(renderMarkdown('```\nsrc/app.ts\n```'), /<a /);
    for (const src of ['/Users/me/app/out/a.png', 'file:///Users/me/app/out/a.png'])
      assert.match(renderMarkdown(`![Shot](${src})`), /data-workspace-image="\/Users\/me\/app\/out\/a\.png"/, src);
    assert.match(renderMarkdown('![Shot](file:///C:/app/a.png)'), /data-workspace-image="C:\/app\/a\.png"/);
    assert.doesNotMatch(renderMarkdown('![Shot](//example.org/a.png)'), /data-workspace-image/);
  }));
