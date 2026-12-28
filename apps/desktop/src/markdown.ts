// Markdown for answers, with code blocks highlighted by Shiki once its grammars load.

import MarkdownIt from "markdown-it";
import type Token from "markdown-it/lib/token.mjs";
import { ref, shallowReactive } from "vue";
import type { DynamicImportLanguageRegistration, HighlighterCore } from "shiki/core";
import { diagramName } from "./diagram";
import { appearance } from "./appearance";

/** Code colours for each theme; the page picks one through the `--shiki-light`/`--shiki-dark` variables. */
export const THEMES = { dark: "vesper", light: "github-light" } as const;

/** Load counter for tests and benchmarks. Renderers subscribe to individual language keys. */
export const highlighterVersion = ref(0);
const loadedLanguages = shallowReactive(new Set<string>());
let highlighter: HighlighterCore | null = null;
let core: Promise<HighlighterCore | null> | undefined;

// Shiki's per-language modules contain the grammars they embed. Group aliases so requests
// for the same bundle share one load, including requests made before the core is ready.
const grammarBundles: [string[], DynamicImportLanguageRegistration][] = [
  [['rust', 'rs'], () => import('shiki/langs/rust.mjs')],
  [['typescript', 'ts', 'cts', 'mts'], () => import('shiki/langs/typescript.mjs')],
  [['tsx'], () => import('shiki/langs/tsx.mjs')],
  [['javascript', 'js', 'cjs', 'mjs'], () => import('shiki/langs/javascript.mjs')],
  [['vue', 'html-derivative', 'markdown-vue', 'vue-directives', 'vue-interpolations', 'vue-sfc-style-variable-injection'], () => import('shiki/langs/vue.mjs')],
  [['json'], () => import('shiki/langs/json.mjs')],
  [['toml'], () => import('shiki/langs/toml.mjs')],
  [['yaml', 'yml'], () => import('shiki/langs/yaml.mjs')],
  [['shellscript', 'bash', 'sh', 'shell', 'zsh'], () => import('shiki/langs/shellscript.mjs')],
  [['python', 'py'], () => import('shiki/langs/python.mjs')],
  [['go'], () => import('shiki/langs/go.mjs')],
  [['c'], () => import('shiki/langs/c.mjs')],
  [['cpp', 'c++', 'cpp-macro', 'glsl', 'regexp', 'regex'], () => import('shiki/langs/cpp.mjs')],
  [['java'], () => import('shiki/langs/java.mjs')],
  [['swift'], () => import('shiki/langs/swift.mjs')],
  [['html'], () => import('shiki/langs/html.mjs')],
  [['css'], () => import('shiki/langs/css.mjs')],
  [['sql'], () => import('shiki/langs/sql.mjs')],
  [['diff'], () => import('shiki/langs/diff.mjs')],
  [['markdown', 'md'], () => import('shiki/langs/markdown.mjs')],
];
const grammars = new Map(grammarBundles.flatMap(([names, load]) => names.map(name => [name, load] as const)));
const requestedGrammars = new Set<DynamicImportLanguageRegistration>();

async function loadCore() {
  // Older WebKit cannot load the JS regex engine. Keep it out of the startup graph.
  try { new RegExp('(?<=a)b', 'd'); } catch { return null; }
  const [{ createHighlighterCore }, { createJavaScriptRegexEngine }] = await Promise.all([
    import('shiki/core'), import('shiki/engine/javascript'),
  ]);
  return highlighter = await createHighlighterCore({
    themes: [import('shiki/themes/vesper.mjs'), import('shiki/themes/github-light.mjs')],
    langs: [],
    // The JavaScript engine needs no WebAssembly, so the strict CSP stays as is.
    engine: createJavaScriptRegexEngine(),
  });
}

function requestGrammar(name: string) {
  const load = grammars.get(name);
  if (!load || requestedGrammars.has(load)) return;
  requestedGrammars.add(load);
  core ??= loadCore().catch(error => {
    console.warn('syntax highlighting unavailable', error);
    return null;
  });
  void core.then(async ready => {
    if (!ready || ready.getLoadedLanguages().includes(name)) return;
    await ready.loadLanguage(load());
    // Include aliases and any embedded grammars made available by this bundle.
    for (const language of ready.getLoadedLanguages()) loadedLanguages.add(language);
    highlighterVersion.value++;
  }).catch(error => console.warn(`syntax highlighting unavailable for ${name}`, error));
}

function escape(text: string) {
  return text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

/** Highlighted code by language and text. A streamed answer is re-rendered about once a frame, and
 * highlighting its finished code blocks again each time was the costliest part of that. Bounded by
 * size alone: a long conversation holds many small blocks, and a count limit below that number
 * made every return to it highlight them all again. */
const highlighted = new Map<string, { html: string | null; bytes: number }>();
const HIGHLIGHT_CACHE_BYTES = 4 * 1024 * 1024;
const MAX_HIGHLIGHT_BYTES = 128 * 1024;
let highlightedBytes = 0;

/** Highlighted `<pre>` for `code`, or `null` while loading or if unsupported. */
export function highlight(code: string, lang: string): string | null {
  const name = lang.trim().toLowerCase();
  if (!name || code.length > MAX_HIGHLIGHT_BYTES) return null;
  if (!loadedLanguages.has(name) || !highlighter) {
    requestGrammar(name);
    return null; // Do not cache plain code while its grammar loads.
  }
  const key = `${name}\0${code}`;
  const cached = highlighted.get(key);
  if (cached !== undefined) {
    // Most recently used last, so the oldest goes first.
    highlighted.delete(key);
    highlighted.set(key, cached);
    return cached.html;
  }
  let html: string | null = null;
  try {
    html = highlighter.codeToHtml(code, { lang: name, themes: THEMES, defaultColor: false });
  } catch {
    html = null;
  }
  const bytes = key.length + (html?.length ?? 0);
  if (bytes <= HIGHLIGHT_CACHE_BYTES) {
    highlighted.set(key, { html, bytes });
    highlightedBytes += bytes;
    while (highlightedBytes > HIGHLIGHT_CACHE_BYTES) {
      const oldestKey = highlighted.keys().next().value;
      if (oldestKey === undefined) break;
      const oldest = highlighted.get(oldestKey);
      highlighted.delete(oldestKey);
      if (oldest) highlightedBytes = Math.max(0, highlightedBytes - oldest.bytes);
    }
  }
  return html;
}

/** The code surface, separate from its header and scroll viewport so live updates can replace
 * its markup without replacing the element the reader is scrolling. */
export function codeSurface(code: string, lang: string, plain = false, lineAnchors = false): string {
  return (plain ? null : highlight(code, lang)) ?? `<pre class="plain"><code>${lineAnchors
    ? code.split("\n").map(line => `<span class="line">${escape(line)}</span>`).join("\n") : escape(code)}</code></pre>`;
}

/** A captioned block for rendered Markdown. */
export function codeBlock(code: string, lang: string, label = lang.trim() || "text", plain = false, lineAnchors = false): string {
  const body = codeSurface(code, lang, plain, lineAnchors);
  return `<div class="code-block"><div class="code-head"><span>${escape(label)}</span><button type="button" class="copy" data-copy>Copy</button></div>${body}</div>`;
}

const md = new MarkdownIt({ html: false, linkify: true, breaks: false });
const defaultValidateLink = md.validateLink;
// Allow local `file://` links so markdown-it keeps them as links instead of dropping the path and
// letting `IMAGE_TEXT` turn the bare label (e.g. `[empty.png](file:///.../empty.png)`) into a
// broken project-root image link. `main.ts` intercepts clicks and enforces project containment.
md.validateLink = (url) => defaultValidateLink(url) || /^file:\/\/(?:localhost)?\//i.test(url.trim());
/** `- [ ] item` and `- [x] item`: a drawn box in place of the brackets. It reports the state the
 * author wrote; the reader cannot tick it. */
md.core.ruler.after('inline', 'task-items', state => {
  const { tokens } = state;
  for (let i = 2; i < tokens.length; i++) {
    if (tokens[i].type !== 'inline' || tokens[i - 1].type !== 'paragraph_open' || tokens[i - 2].type !== 'list_item_open') continue;
    const first = tokens[i].children?.[0];
    const mark = first?.type === 'text' ? /^\[([ xX])\]\s+/.exec(first.content) : null;
    if (!first || !mark) continue;
    const done = mark[1] !== ' ';
    first.content = first.content.slice(mark[0].length);
    const box = new state.Token('html_inline', '', 0);
    box.content = `<span class="task-box${done ? ' done' : ''}" role="img" aria-label="${done ? 'Done' : 'Not done'}"></span>`;
    tokens[i].children!.unshift(box);
    tokens[i - 2].attrJoin('class', 'task-item');
  }
});
const renderImage = md.renderer.rules.image!;
md.renderer.rules.image = (tokens, idx, options, env: RenderEnv, renderer) => {
  const token = tokens[idx];
  const src = token.attrGet("src");
  const inlineGif = src && /^data:image\/gif[;,]/i.test(src);
  const alt = renderer.renderInlineAsText(token.children ?? [], options, env) || (inlineGif ? 'Animation' : src || 'image');
  const relative = src && /^(?![\\/]|[a-z][a-z\d+.-]*:)[^?#]+$/i.test(src);
  const media = relative && src.match(/\.(gif|mp4|m4v|mov|webm)$/i);
  if (src && (media || inlineGif)) {
    const kind = inlineGif || /\.gif$/i.test(src) ? 'gif' : 'video';
    const player = `<span data-workspace-media="${escape(src)}" data-kind="${kind}">${escape(alt)}</span>`;
    // The document handles links during capture. Keep interactive controls outside the anchor
    // and retain its original accessible label and destination.
    if (!env.inLink) return player;
    (env.linkPlayers ??= []).push(player);
    return escape(alt);
  }
  // Relative raster images belong to the workspace and load through the app. The CSP blocks every
  // other image except inline data, so show those as a link or label instead of a broken icon.
  if (relative && /\.(png|jpe?g|webp)$/i.test(src)) {
    token.attrSet("data-workspace-image", src);
    token.attrs?.splice(token.attrIndex("src"), 1);
    return renderImage(tokens, idx, options, env, renderer);
  }
  if (src && /^data:image\/(png|jpeg|webp);/i.test(src)) return renderImage(tokens, idx, options, env, renderer);
  const label = escape(`Image: ${alt}`);
  return !env.inLink && src && /^https?:/i.test(src) ? `<a href="${escape(src)}">${label}</a>` : `<span class="image-ref">${label}</span>`;
};
// markdown-it accepts EOF as an implicit closing fence. Its source map includes both
// delimiters only for an explicit close; token.content contains just the body lines.
function closedFence(token: Token) {
  if (!token.map) return false;
  const bodyLines = token.content ? token.content.replace(/\n$/, '').split('\n').length : 0;
  return token.map[1] - token.map[0] === bodyLines + 2;
}

md.renderer.rules.fence = (tokens, idx, _options, env: RenderEnv | undefined) => {
  const token = tokens[idx];
  const lang = token.info.trim().split(/\s+/)[0] ?? "";
  const growing = !!env?.streaming && !closedFence(token);
  const source = (code: string, language: string) => {
    const name = language.toLowerCase();
    if (!growing && name && code.length <= MAX_HIGHLIGHT_BYTES && env?.pending && !loadedLanguages.has(name)) {
      env.pending.push(name);
    }
    return codeBlock(code, language, undefined, growing);
  };
  if (lang.toLowerCase() === 'dial-app' && env?.cards && token.content.length <= 24000) {
    if (growing) return '<div class="reply-app" role="status" aria-busy="true">Preparing interactive example…</div>';
    return `<div class="reply-app"><details open><summary>Interactive example source</summary>${source(token.content.trimEnd(), 'json')}</details></div>`;
  }
  if (lang.toLowerCase() === 'mermaid' && env?.diagrams && token.content.length <= 12000) {
    const name = diagramName(token.content);
    const details = growing ? '' : `<details><summary>${name} source</summary>${source(token.content.trimEnd(), 'mermaid')}</details>`;
    return `<figure class="reply-diagram" aria-busy="true"><figcaption role="status">Drawing diagram…</figcaption>${details}</figure>`;
  }
  return source(token.content.replace(/\n$/, ""), lang);
};

// Tables share the code block's header, so every copyable block looks and works the same.
md.renderer.rules.table_open = () => '<div class="table-block"><div class="code-head"><span>Table</span><button type="button" class="copy" data-copy>Copy</button></div><table>\n';
md.renderer.rules.table_close = () => '</table></div>\n';

// Image files the answer names (`out.png`, `images/a sunset.png` in code, `./b.jpg` in prose)
// become links that open the image viewer; the click handler in `main.ts` takes `data-image-path`.
function isImageCode(path: string): boolean {
  const slash = path.lastIndexOf('/');
  const directory = path.slice(0, slash + 1);
  const file = path.slice(slash + 1);
  return !/[\s`<>"'|*?:]/.test(directory) && /^[^\s/`<>"'|*?:][^/`<>"'|*?:]*\.(?:png|jpe?g|gif|webp)$/i.test(file);
}
const IMAGE_TEXT = /(^|[\s(["'])((?:\.{1,2}\/|\/)?(?:[\w@.+-]+\/)*[\w@+-][\w@.+-]*\.(?:png|jpe?g|gif|webp))(?=$|[\s)\]"',;:!?]|\.(?:\s|$))/gi;

function imageLink(path: string, inner: string) {
  return `<a href="${escape(encodeURI(path))}" class="image-path" data-image-path="${escape(path)}">${inner}</a>`;
}

// markdown-it emits balanced link tokens. Carry their state forward rather than
// rescanning the preceding siblings for every text and inline code token.
for (const type of ['link_open', 'link_close']) {
  md.renderer.rules[type] = (tokens, idx, options, env: RenderEnv, renderer) => {
    env.inLink = type === 'link_open';
    const tag = renderer.renderToken(tokens, idx, options);
    if (env.inLink || !env.linkPlayers) return tag;
    const players = env.linkPlayers.join('');
    env.linkPlayers = undefined;
    return tag + players;
  };
}

md.renderer.rules.code_inline = (tokens, idx, _options, env: RenderEnv) => {
  const code = tokens[idx].content;
  const html = `<code>${escape(code)}</code>`;
  return !env.inLink && isImageCode(code.trim()) && !/^[a-z][a-z\d+.-]*:/i.test(code.trim())
    ? imageLink(code.trim(), html)
    : html;
};
md.renderer.rules.text = (tokens, idx, _options, env: RenderEnv) => {
  const text = tokens[idx].content;
  if (env.inLink) return escape(text);
  let out = "";
  let last = 0;
  for (const m of text.matchAll(IMAGE_TEXT)) {
    const start = m.index! + m[1].length;
    out += escape(text.slice(last, start)) + imageLink(m[2], escape(m[2]));
    last = start + m[2].length;
  }
  return out + escape(text.slice(last));
};

interface RenderEnv {
  streaming: boolean;
  cards: boolean;
  diagrams: boolean;
  references?: unknown;
  inLink?: boolean;
  linkPlayers?: string[];
  pending?: string[];
}

function renderEnv(streaming: boolean): RenderEnv {
  return { streaming, cards: appearance.cards, diagrams: appearance.diagrams };
}

function renderParts(text: string, env: RenderEnv, paragraphEnd?: (line: number, count: number) => void): string[] {
  const tokens = md.parse(text, env);
  const parts: string[] = [];
  let from = 0;
  const flush = (end: number) => {
    if (end > from) {
      parts.push(md.renderer.render(tokens.slice(from, end), md.options, env));
      const block = tokens[from];
      if (block.type === 'paragraph_open' && block.map) paragraphEnd?.(block.map[1], parts.length);
    }
    from = end;
  };
  for (const [i, token] of tokens.entries()) {
    // Never split a list, blockquote, table or other container across HTML fragments.
    if (token.level === 0 && token.nesting !== -1) flush(i);
  }
  flush(tokens.length);
  return parts;
}

/** Keep top-level blocks in stable DOM fragments. Later reference definitions can still
 * change the rendering of earlier text. */
export function renderMarkdownParts(text: string, streaming = false): string[] {
  return renderParts(text, renderEnv(streaming));
}

const MAX_STREAM_TEXT = 256 * 1024;
const MAX_STREAM_HTML = 512 * 1024;

/** One append-only cache per rendered message, using blank lines after top-level paragraphs
 * as barriers. A paragraph before a whole blank line cannot become a table or setext heading,
 * and earlier containers and fences have already ended. Everything past the barrier is reparsed. */
export function createMarkdownStream() {
  let cache: { text: string; offset: number; parts: string[]; size: number; env: RenderEnv } | undefined;
  return (text: string, streaming = false): string[] => {
    const env = renderEnv(streaming);
    if (!streaming || text.length > MAX_STREAM_TEXT) {
      cache = undefined;
      return renderParts(text, env);
    }
    // Reading the cached prefix's missing language keys on each append keeps Vue
    // subscribed even when the tail no longer contains a fence.
    if (cache && (cache.env.cards !== env.cards || cache.env.diagrams !== env.diagrams ||
        !text.startsWith(cache.text) || cache.env.pending?.some(name => loadedLanguages.has(name)))) cache = undefined;

    const offset = cache?.offset ?? 0;
    const tail = text.slice(offset);
    const pending: string[] = [];
    env.pending = pending;
    let cut = 0, count = 0, pendingCount = 0, line = 0, lineStart = 0;
    const newline = /\r\n?|\n/g;
    const blankLine = /[ \t]*(?:\r\n?|\n)/y;
    const parts = renderParts(tail, env, (endLine, partCount) => {
      while (line < endLine) {
        if (!newline.exec(tail)) {
          lineStart = tail.length;
          return;
        }
        line++;
        lineStart = newline.lastIndex;
      }
      blankLine.lastIndex = lineStart;
      if (blankLine.test(tail)) {
        // Keep the blank line in the tail, so a chunk ending in CR can still form CRLF.
        cut = lineStart;
        count = partCount;
        pendingCount = pending.length;
      }
    });
    // References are document-wide, including ones newly completed in the tail.
    if (env.references) {
      cache = undefined;
      return offset ? renderMarkdownParts(text, streaming) : parts;
    }

    const prefix = cache?.parts ?? [];
    const size = cache?.size ?? 0;
    const committed = parts.slice(0, count);
    const nextSize = committed.reduce((sum, html) => sum + html.length, size);
    if (cut && nextSize <= MAX_STREAM_HTML) {
      const missing = new Set(cache?.env.pending);
      for (let i = 0; i < pendingCount; i++) missing.add(pending[i]);
      env.pending = [...missing];
      cache = { text, offset: offset + cut, parts: prefix.concat(committed), size: nextSize, env };
    } else if (cache) {
      cache.text = text;
    }
    return prefix.concat(parts);
  };
}

export function renderMarkdown(text: string, streaming = false): string {
  return renderMarkdownParts(text, streaming).join('');
}
