<script setup lang="ts">
import { getCurrentInstance, h, ref, render, watch, type VNode } from "vue";
import { files, type ImageFile } from "../bridge";
import { parseChatApp } from "../chatApp";
import { diagramName, renderDiagram, shownTheme } from "../diagram";
import ChatApp from "./ChatApp.vue";
import TranscriptMedia from './TranscriptMedia.vue';
import { viewAttachment, viewImage } from "../imageViewer";
import { trackOverflow, trackReadableOverflow } from "../scrollFade";
import { citedSource, type AnswerSources } from '../answerSources';
import SourcePreview from './SourcePreview.vue';
const props = defineProps<{ html: string; workspaceRoot: string; cardScope?: string; nested?: boolean; sources?: AnswerSources }>();
const appContext = getCurrentInstance()?.appContext ?? null;
const prose = ref<HTMLDivElement | null>(null);

// A late grammar load replaces text nodes. Defer only the cosmetic change to a
// selected code block; new source and changes of context must render immediately.
const displayed = ref(props.html);
watch([() => props.html, () => props.workspaceRoot, () => props.cardScope], ([html, root, scope], [, oldRoot, oldScope], cleanup) => {
  const el = prose.value;
  const selected = () => {
    const selection = window.getSelection();
    return el && selection?.rangeCount && !selection.isCollapsed && selection.getRangeAt(0).intersectsNode(el);
  };
  if (el && root === oldRoot && scope === oldScope && html.startsWith('<div class="code-block">') && selected()) {
    const next = document.createElement('template');
    next.innerHTML = html;
    if (next.content.textContent === el.textContent) {
      const resume = () => {
        if (selected()) return;
        document.removeEventListener('selectionchange', resume);
        displayed.value = html;
      };
      document.addEventListener('selectionchange', resume);
      cleanup(() => document.removeEventListener('selectionchange', resume));
      return;
    }
  }
  displayed.value = html;
});

// Preserve the actual scroller and selected prefix while a simple surface grows.
// Compare parsed nodes, not source offsets: Markdown can revise earlier rows via
// reference definitions. Cards and media still need a complete mount cycle.
function extendSurface(el: HTMLElement, html: string) {
  const current = el.firstElementChild;
  if (!current || el.childElementCount !== 1) return false;
  const code = current.matches('.code-block') && html.startsWith('<div class="code-block">');
  const table = current.matches('.table-block') && html.startsWith('<div class="table-block">');
  if (!code && !table) return false;
  const template = document.createElement('template');
  template.innerHTML = html;
  const next = template.content.firstElementChild;
  if (!next || template.content.childElementCount !== 1) return false;
  if (code) {
    const before = current.querySelector('pre.plain > code');
    const after = next.querySelector('pre.plain > code');
    if (!before || !after || !current.firstElementChild?.isEqualNode(next.firstElementChild)) return false;
    const prefix = before.textContent ?? '';
    const source = after.textContent ?? '';
    if (!source.startsWith(prefix)) return false;
    if (before.lastChild instanceof Text) before.lastChild.appendData(source.slice(prefix.length));
    else before.append(source);
    return true;
  }
  const media = '[data-workspace-image], [data-workspace-media]';
  if (current.querySelector(media) || next.querySelector(media) ||
      !current.querySelector('thead')?.isEqualNode(next.querySelector('thead'))) return false;
  const body = current.querySelector('tbody');
  const updated = next.querySelector('tbody');
  if (!updated) return false;
  if (!body) {
    current.querySelector('table')?.append(updated, '\n');
    return true;
  }
  if (updated.rows.length < body.rows.length) return false;
  let shared = 0;
  while (shared < body.rows.length && body.rows[shared].isEqualNode(updated.rows[shared])) shared++;
  if (shared < body.rows.length - 1) return false;
  // Replace only an unfinished row and append any new rows with the renderer's
  // separators, so copy/find see the same text as a complete render.
  // `rows` is live: after each move the next new row occupies the same index.
  if (shared < body.rows.length) body.rows[shared].replaceWith(updated.rows[shared]);
  while (updated.rows.length > shared) body.append(updated.rows[shared], '\n');
  return true;
}

// When a fence closes or highlighting arrives, remember active readers across replacement.
const surfaces = 'table, .code-block pre';
const positions = new Map<number, { tag: string; text: string; left: number; focused: boolean }>();
watch(displayed, () => {
  prose.value?.querySelectorAll<HTMLElement>(surfaces).forEach((node, index) => {
    const focused = node === document.activeElement;
    if (node.scrollLeft || focused) positions.set(index, {
      tag: node.tagName, text: node.textContent ?? '', left: node.scrollLeft, focused,
    });
  });
});

// Preserve in-flight reads while a reply streams, but drop images removed from the message.
let cacheRoot = "";
let previews = new Map<string, Promise<ImageFile>>();
watch([displayed, prose, () => props.workspaceRoot, () => props.sources], ([html, el, root, sources], [, oldEl, oldRoot], cleanup) => {
  if (!el) return;
  const sameSurface = root === oldRoot && el === oldEl;
  if (!sameSurface) positions.clear();
  // Both paths consume the same renderer-produced HTML (raw Markdown HTML is disabled).
  if (!sameSurface || !extendSurface(el, html)) el.innerHTML = html;
  const previous = root === cacheRoot ? previews : new Map<string, Promise<ImageFile>>();
  previews = new Map();
  cacheRoot = root;
  let current = true;
  cleanup(() => { current = false; });
  const stops: (() => void)[] = [];
  cleanup(() => { for (const stop of stops) stop(); });
  el.querySelectorAll<HTMLElement>(surfaces).forEach((node, index) => {
    const previous = positions.get(index);
    const resume = previous && node.tagName === previous.tag && node.textContent === previous.text;
    if (resume) node.scrollLeft = previous.left;
    node.classList.add('scroll-x');
    stops.push(trackReadableOverflow(node));
    if (resume && previous.focused && node.tabIndex === 0 && document.activeElement === document.body) {
      node.focus({ preventScroll: true });
    }
  });
  positions.clear();
  const mounts: HTMLElement[] = [];
  function mount(view: VNode, target: HTMLElement) {
    // These mounts render outside this component's tree; share the app context.
    view.appContext = appContext;
    render(view, target);
    mounts.push(target);
  }
  if (sources) {
    for (const link of el.querySelectorAll<HTMLAnchorElement>('a[href]')) {
      const source = citedSource(sources, link.href);
      if (!source) continue;
      const target = document.createElement('span');
      link.after(target);
      mount(h(SourcePreview, { source, link }), target);
    }
  }
  let cardIndex = 0;
  for (const details of props.nested ? [] : el.querySelectorAll<HTMLDetailsElement>('.reply-app > details')) {
    const cardScope = props.cardScope && `${props.cardScope}:${cardIndex++}`;
    const app = parseChatApp(details.querySelector('pre')?.textContent ?? '');
    if (!app) {
      details.querySelector('summary')!.textContent = 'Interactive example unavailable · View source';
      continue;
    }
    const target = document.createElement('div');
    details.before(target);
    mount(h(ChatApp, { app, workspaceRoot: root, cardScope }), target);
    details.open = false;
  }
  cleanup(() => { for (const mount of mounts) { render(null, mount); mount.remove(); } });
  for (const figure of el.querySelectorAll<HTMLElement>('figure.reply-diagram')) {
    void displayDiagram(figure, () => current, stops);
  }
  for (const player of el.querySelectorAll<HTMLElement>('[data-workspace-media]')) {
    const target = document.createElement('span');
    const label = player.textContent ?? '';
    const caption = document.createElement('span');
    caption.textContent = label;
    caption.hidden = true;
    player.replaceChildren(caption, target);
    mount(h(TranscriptMedia, { label, path: player.dataset.workspaceMedia!,
      kind: player.dataset.kind === 'gif' ? 'gif' : 'video', workspaceRoot: root }), target);
  }
  for (const img of el.querySelectorAll<HTMLImageElement>("img[data-workspace-image]")) {
    const src = img.dataset.workspaceImage!;
    // Preserve authored links. Only standalone images can be their own viewer button.
    const link = img.closest('a');
    const button = document.createElement('button');
    button.type = 'button';
    const label = img.alt || src;
    function preview(load: Promise<ImageFile>) {
      previews.set(src, load);
      function unavailable() {
        if (!current) return;
        if (previews.get(src) === load) previews.delete(src);
        const note = document.createElement('span');
        note.setAttribute('role', 'status');
        note.textContent = `Preview unavailable: ${label}`;
        img.replaceWith(note);
        button.className = 'btn btn-secondary retry-image';
        button.textContent = 'Retry';
        button.setAttribute('aria-label', `Retry preview of ${label}`);
        button.onclick = () => {
          button.remove();
          img.removeAttribute('src');
          note.replaceWith(img);
          preview(previews.get(src) ?? read());
        };
        (link ?? note).after(button);
      }
      void load.then(({ url }) => {
        if (!current) return;
        if (!url) return unavailable();
        img.addEventListener('error', unavailable, { once: true });
        img.onload = () => {
          if (!current || link) return;
          button.className = 'image-preview';
          button.setAttribute('aria-label', `View ${label}`);
          button.onclick = () => viewImage(decodeURIComponent(src));
          img.replaceWith(button);
          button.replaceChildren(img);
        };
        img.src = url;
      }, unavailable);
    }
    const read = () => Promise.resolve().then(() => files.readTranscriptImage(root, decodeURIComponent(src)));
    preview(previews.get(src) ?? previous.get(src) ?? read());
  }
}, { flush: "post" });

async function displayDiagram(figure: HTMLElement, current: () => boolean, stops: (() => void)[]) {
  const details = figure.querySelector('details');
  const source = details?.querySelector('code')?.textContent;
  if (!details) return; // The streaming placeholder has no source until the fence closes.
  const caption = figure.querySelector('figcaption')!;
  if (!source) {
    caption.textContent = 'Diagram preview unavailable';
    figure.removeAttribute('aria-busy');
    details.open = true;
    return;
  }
  const name = diagramName(source);
  try {
    // Transparent, so the diagram sits on the conversation itself rather than on a panel.
    const diagram = await renderDiagram(source, name);
    if (!current()) return;
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'scroll-x';
    button.setAttribute('aria-label', `Enlarge ${name.toLowerCase()}`);
    button.title = `Enlarge ${name.toLowerCase()}`;
    // The viewer has its own surface, so enlarge an opaque rendering of the palette on screen.
    button.onclick = () => viewAttachment({ name, url: diagram.opaqueURL(shownTheme(diagram.images)) });
    button.append(...diagram.images);
    details.before(button);
    if (diagram.data) {
      const { title, columns, rows } = diagram.data;
      const data = document.createElement('details');
      const summary = document.createElement('summary');
      summary.textContent = 'View data';
      const table = document.createElement('table');
      table.setAttribute('aria-label', title || name);
      const header = table.createTHead().insertRow();
      for (const column of columns) {
        const th = document.createElement('th');
        th.textContent = column;
        header.append(th);
      }
      const body = table.createTBody();
      for (const values of rows) {
        const row = body.insertRow();
        for (const value of values) row.insertCell().textContent = value;
      }
      data.append(summary, table);
      details.before(data);
    }
    stops.push(trackOverflow(button, wide => figure.classList.toggle('wide', wide)));
    caption.textContent = name;
  } catch {
    if (current()) {
      caption.textContent = `${name} preview unavailable`;
      details.open = true;
    }
  } finally {
    if (current()) figure.removeAttribute('aria-busy');
  }
}
</script>

<template>
  <div :key="cardScope" ref="prose" class="markdown-part" />
</template>

<style scoped>
.markdown-part :deep(.image-preview) { max-width: 100%; cursor: zoom-in; }
.markdown-part :deep(.retry-image) { margin-inline-start: var(--space-sm); }
.markdown-part :deep(.reply-app[aria-busy]), .markdown-part :deep(.reply-diagram[aria-busy] figcaption) {
  padding: var(--space-sm-md) var(--space-lg);
  font: 500 var(--text-sm) / 1.4 var(--font-ui);
  color: var(--text-muted);
}
</style>
