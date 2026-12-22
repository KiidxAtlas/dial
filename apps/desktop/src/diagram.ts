// Keep generated SVG inert: show as images, never insert as markup.
import { answerChart, type ChartData } from './answerCharts.ts';

export type DiagramTheme = 'light' | 'dark';

/** The Graphite colours from styles.css, one set per theme; CSS shows the one in effect. A diagram
 * is drawn as an image, so it cannot read the tokens itself: keep these in step with them.
 * Nodes are translucent, so they read as glass over the conversation or background art. */
const THEMES = {
  dark: { bg: '#161616', fg: '#ececec', line: 'rgb(235 235 235 / 0.34)', accent: '#e3b341', muted: '#bdbdbd', surface: 'rgb(38 38 38 / 0.72)', border: 'rgb(235 235 235 / 0.18)' },
  light: { bg: '#f6f6f4', fg: '#161616', line: 'rgb(22 22 22 / 0.3)', accent: '#7b5400', muted: '#4a4a4a', surface: 'rgb(251 251 250 / 0.82)', border: 'rgb(22 22 22 / 0.16)' },
} as const;
const LAYOUT = { padding: 14, nodeSpacing: 34, layerSpacing: 52, font: 'system-ui, -apple-system, sans-serif' };
/** A wide diagram may shrink this much to fit; past that it keeps its size and scrolls sideways,
 * so labels stay readable. */
const MIN_SCALE = 0.8;
/** Dial's touch on the renderer's output: rounded nodes, accent-tinted decisions, chip labels, edges that draw in. */
const STYLE = `
  .node rect { stroke-width: 1px; }
  .node[data-shape="diamond"] polygon, .node[data-shape="diamond"] path {
    fill: color-mix(in srgb, var(--accent) 16%, var(--_node-fill));
    stroke: color-mix(in srgb, var(--accent) 55%, transparent);
  }
  .edge { stroke-width: 1.25px; stroke-linecap: round; stroke-linejoin: round; }
  .edge-label rect { fill: var(--_node-fill); stroke: color-mix(in srgb, var(--accent) 35%, transparent); }
  .edge-label text { fill: var(--accent); font-weight: 500; }
  .xychart-bar { rx: 4px; }
  @media (prefers-reduced-motion: no-preference) {
    .edge[pathLength] { stroke-dasharray: 1; stroke-dashoffset: 1; animation: draw 0.9s 0.15s cubic-bezier(0.2, 0.8, 0.2, 1) forwards; }
    .node, .edge-label, .xychart-bar, .xychart-dot { animation: rise 0.5s cubic-bezier(0.2, 0.8, 0.2, 1) both; }
    @keyframes draw { to { stroke-dashoffset: 0; } }
    @keyframes rise { from { opacity: 0; } }
  }
`;

function style(svg: string) {
  return svg
    .replace(/@import url\([^)]*\);/, '')
    .replace('</style>', `${STYLE}</style>`)
    .replace(/(<g class="node"[^>]*>\s*<rect[^>]*?) rx="0" ry="0"/g, '$1 rx="9" ry="9"')
    .replace(/(<g class="edge-label"[^>]*>\s*<rect[^>]*?) rx="2" ry="2"/g, '$1 rx="11" ry="11"')
    .replace(/<polyline class="edge"([^>]*data-style="solid")/g, '<polyline class="edge" pathLength="1"$1');
}

const url = (svg: string) => `data:image/svg+xml;charset=utf-8,${encodeURIComponent(style(svg))}`;

const EXTENDED: [RegExp, string][] = [
  [/^gantt\b/, 'Gantt chart'],
  [/^quadrantChart\b/, 'Quadrant chart'],
  [/^gitGraph\b/, 'Git graph'],
  [/^sankey(-beta)?\b/, 'Sankey diagram'],
  [/^treemap(-beta)?\b/, 'Treemap'],
];

const DIAGRAM_NAMES: [RegExp, string][] = [
  [/^xychart(-beta)?\b/, 'Chart'],
  [/^(flowchart|graph)\b/, 'Flowchart'],
  [/^sequenceDiagram\b/, 'Sequence diagram'],
  [/^stateDiagram(-v2)?\b/, 'State diagram'],
  [/^classDiagram\b/, 'Class diagram'],
  [/^erDiagram\b/, 'Entity diagram'],
  [/^timeline\b/, 'Timeline'],
  [/^pie\b/, 'Pie chart'],
  [/^mindmap\b/, 'Mind map'],
  ...EXTENDED,
];
/** What a Mermaid source draws, for its caption: "Flowchart", "Chart"…, or "Diagram" for the rest. */
export function diagramName(source: string) {
  const head = source.trimStart();
  return DIAGRAM_NAMES.find(([kind]) => kind.test(head))?.[1] ?? 'Diagram';
}

export interface RenderedDiagram {
  data?: ChartData;
  /** Transparent light and dark renderings, decoded, classed `diagram-light`/`diagram-dark`. */
  images: HTMLImageElement[];
  /** The raw (dark) SVG, for reading node positions. */
  svg: string;
  /** An opaque rendering of `theme`, for the image viewer's own surface. */
  opaqueURL(theme: DiagramTheme): string;
}

/** Flowchart arrows that Mermaid reads without spaces but the renderer only reads when spaced:
 * `A-->B` parses as a node `A--`, and `A -.label.-> B` silently drops the edge and `B`. */
const TEXT_ARROW = /(^|[^-.=])(<?)(--|-\.|==)(?![->.=])\s*([^|]+?)\s*(-->|---|\.->|\.-|==>|===)(?![->.=])/g;
const ARROW = /(^|[^-.=<])(<?)(-->|-\.->|==>|---|-\.-|===)(?![->.=])/g;
const OPEN = '[({';
const CLOSE = ')]}';

/** `source` with flowchart arrows spaced out. Node text in brackets or quotes and `|edge labels|`
 * are left as written; other diagram types are returned unchanged. */
export function spaceArrows(source: string): string {
  return prepareDiagram(source).spaced;
}

function prepareDiagram(source: string) {
  let minEdges = 0;
  if (!/^\s*(flowchart|graph)\b/.test(source)) return { spaced: source, minEdges };
  const spaced = source.split('\n').map(line => {
    if (/^\s*%%/.test(line)) return line;
    let out = '';
    let free = '';
    let depth = 0;
    let quote = false;
    let pipe = false;
    const flush = () => {
      // Count operators outside labels, not nodes: a single arrow can fan out to several targets.
      const operators = free.replace(TEXT_ARROW, '$1 --> ');
      minEdges += operators.match(ARROW)?.length ?? 0;
      out += free.replace(TEXT_ARROW, '$1 $2$3 $4 $5 ').replace(ARROW, '$1 $2$3 ');
      free = '';
    };
    for (const ch of line) {
      if (!depth && !quote && !pipe) {
        if (ch !== '"' && ch !== '|' && !OPEN.includes(ch)) { free += ch; continue; }
        flush();
        // An edge label must follow its arrow directly: `-->|yes|`.
        if (ch === '|') { out = out.replace(/(-->|-\.->|==>|---|-\.-|===)\s+$/, '$1'); pipe = true; }
        else if (ch === '"') quote = true;
        else depth = 1;
        out += ch;
        continue;
      }
      out += ch;
      if (quote) quote = ch !== '"';
      else if (ch === '"') quote = true;
      else if (pipe) pipe = ch !== '|';
      else if (OPEN.includes(ch)) depth++;
      else if (CLOSE.includes(ch)) depth--;
    }
    flush();
    return out;
  }).join('\n');
  return { spaced, minEdges };
}

// Mermaid configuration is global. Serialize the entire two-palette job so
// concurrent replies cannot change another render's theme during lazy imports.
let pending = Promise.resolve();
let nextDiagram = 0;
function extendedDiagram(source: string) {
  const job = pending.then(async () => {
    // Only plain diagram syntax: no configuration, markup, links or actions.
    if (source.length > 12000 || source.split('\n').length > 150 || /%%\s*\{|^\s*---|[<>]|\b(?:click|href|call)\s|url\s*\(|:\/\//im.test(source)) {
      throw new Error('Unsupported diagram syntax');
    }
    const { default: mermaid } = await import('mermaid');
    const result = { light: '', dark: '' };
    const host = document.createElement('div');
    host.style.cssText = 'position:fixed;left:-10000px;top:0;width:800px;visibility:hidden;pointer-events:none';
    host.setAttribute('aria-hidden', 'true');
    document.body.append(host);
    try {
      for (const theme of ['light', 'dark'] as const) {
        mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', htmlLabels: false,
          suppressErrorRendering: true, theme: theme === 'dark' ? 'dark' : 'default',
          gantt: { axisFormat: '%b %d' }, sankey: { prefix: ' · ' },
          fontFamily: LAYOUT.font, maxEdges: 150 });
        const { svg } = await mermaid.render(`dialDiagram${++nextDiagram}`, source, host);
        // Responsive SVGs need intrinsic dimensions when used as standalone images.
        const root = new DOMParser().parseFromString(svg, 'image/svg+xml').documentElement;
        const [, , width, height] = (root.getAttribute('viewBox') ?? '').split(/[ ,]+/).map(Number);
        if (root.localName !== 'svg' || !(width > 0 && height > 0 && width <= 8192 && height <= 8192)) {
          throw new Error('Invalid diagram size');
        }
        root.setAttribute('width', String(Math.ceil(width)));
        root.setAttribute('height', String(Math.ceil(height)));
        // Multiply makes Sankey flows nearly black on dark backgrounds.
        for (const link of root.querySelectorAll<SVGElement>('.links .link')) {
          link.style.setProperty('mix-blend-mode', 'normal', 'important');
        }
        result[theme] = new XMLSerializer().serializeToString(root);
      }
      return result;
    } finally {
      host.remove();
    }
  });
  pending = job.then(() => {}, () => {});
  return job;
}

/** Render `source` in both palettes. Throws when Mermaid cannot parse it. */
export async function renderDiagram(source: string, alt = diagramName(source)): Promise<RenderedDiagram> {
  const chart = answerChart(source);
  const extended = EXTENDED.some(([kind]) => kind.test(source.trimStart())) ? await extendedDiagram(source) : null;
  const renderer = chart || extended ? null : await import('beautiful-mermaid');
  const { spaced, minEdges } = prepareDiagram(source);
  const draw = (theme: DiagramTheme, opaque = false) => {
    if (chart) return chart.draw(THEMES[theme], opaque);
    if (extended) return opaque ? extended[theme].replace(/<svg\b[^>]*>/, tag =>
      `${tag}<style>svg{background-color:${THEMES[theme].bg}}</style>`) : extended[theme];
    return renderer!.renderMermaidSVG(spaced, { ...THEMES[theme], ...LAYOUT, ...(opaque ? { padding: 32 } : { transparent: true }) });
  };
  const svgs = { light: '', dark: '' };
  const images = await Promise.all((['light', 'dark'] as const).map(async theme => {
    svgs[theme] = draw(theme);
    // The renderer can silently stop at an incomplete connection and return a plausible SVG.
    if (minEdges && (svgs[theme].match(/<polyline class="edge"/g)?.length ?? 0) < minEdges) {
      throw new Error('Incomplete flowchart preview');
    }
    const img = new Image();
    img.src = url(svgs[theme]);
    img.alt = alt;
    img.className = `diagram-${theme}`;
    img.dataset.theme = theme;
    await img.decode();
    if (img.naturalWidth) img.style.minWidth = `${Math.round(img.naturalWidth * MIN_SCALE)}px`;
    return img;
  }));
  return {
    images,
    svg: svgs.dark,
    data: chart?.data,
    opaqueURL: theme => url(draw(theme, true)),
  };
}

/** Which rendering is on screen: the one CSS shows for the current theme. */
export function shownTheme(images: HTMLImageElement[]): DiagramTheme {
  return ((images.find(img => img.offsetParent) ?? images[1]).dataset.theme ?? 'dark') as DiagramTheme;
}

/** A node's or subgraph's box in percent of the diagram, so an overlay scales with the image. */
export interface NodeBox { id: string; label: string; left: number; top: number; width: number; height: number }

/** Node and subgraph boxes read from rendered SVG (parsed as data, never attached to the page).
 * Subgraphs come first, in document order, so the nodes inside them sit on top. */
export function nodeBoxes(svg: string): NodeBox[] {
  const doc = new DOMParser().parseFromString(svg, 'image/svg+xml');
  const root = doc.documentElement;
  const [vx, vy, vw, vh] = (root.getAttribute('viewBox') ?? '').split(/[\s,]+/).map(Number);
  if (!(vw > 0 && vh > 0)) return [];
  const boxes: NodeBox[] = [];
  for (const node of [...root.querySelectorAll('g.subgraph[data-id]'), ...root.querySelectorAll('g.node[data-id]')]) {
    const xs: number[] = [];
    const ys: number[] = [];
    const n = (el: Element, name: string) => Number(el.getAttribute(name) ?? NaN);
    for (const el of node.querySelectorAll('rect, polygon, circle, ellipse')) {
      if (el.tagName === 'rect') { xs.push(n(el, 'x'), n(el, 'x') + n(el, 'width')); ys.push(n(el, 'y'), n(el, 'y') + n(el, 'height')); }
      else if (el.tagName === 'circle') { const r = n(el, 'r'); xs.push(n(el, 'cx') - r, n(el, 'cx') + r); ys.push(n(el, 'cy') - r, n(el, 'cy') + r); }
      else if (el.tagName === 'ellipse') { xs.push(n(el, 'cx') - n(el, 'rx'), n(el, 'cx') + n(el, 'rx')); ys.push(n(el, 'cy') - n(el, 'ry'), n(el, 'cy') + n(el, 'ry')); }
      else for (const pair of (el.getAttribute('points') ?? '').trim().split(/\s+/)) { const [x, y] = pair.split(',').map(Number); xs.push(x); ys.push(y); }
    }
    const fx = xs.filter(Number.isFinite);
    const fy = ys.filter(Number.isFinite);
    if (!fx.length || !fy.length) continue;
    const [x0, x1, y0, y1] = [Math.min(...fx), Math.max(...fx), Math.min(...fy), Math.max(...fy)];
    boxes.push({
      id: node.getAttribute('data-id')!,
      label: node.getAttribute('data-label') ?? node.getAttribute('data-id')!,
      left: ((x0 - vx) / vw) * 100,
      top: ((y0 - vy) / vh) * 100,
      width: ((x1 - x0) / vw) * 100,
      height: ((y1 - y0) / vh) * 100,
    });
  }
  return boxes;
}
