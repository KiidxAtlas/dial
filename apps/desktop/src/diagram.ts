// Keep generated SVG inert: show as images, never insert as markup.
import { answerChart, type ChartData } from './answerCharts.ts';

export type DiagramTheme = 'light' | 'dark';

/** The Graphite colours from styles.css, one set per theme; CSS shows the one in effect. A diagram
 * is drawn as an image, so it cannot read the tokens itself: keep these in step with them.
 * Nodes and labels are opaque: the line they sit on must not show through the text. */
const THEMES = {
  dark: { bg: '#161616', fg: '#ececec', line: '#76787a', accent: '#e3b341', muted: '#bdbdbd', surface: '#242526', border: '#3d3f41' },
  light: { bg: '#f6f6f4', fg: '#161616', line: '#94958f', accent: '#7b5400', muted: '#4a4a4a', surface: '#ffffff', border: '#d3d3cf' },
} as const;
const LAYOUT = { padding: 14, nodeSpacing: 34, layerSpacing: 52, font: 'system-ui, -apple-system, sans-serif' };
/** A wide diagram may shrink this much to fit; past that it keeps its size and scrolls sideways,
 * so labels stay readable. */
const MIN_SCALE = 0.8;
/** Dial's touch on the renderer's output. Nodes arrive in reading order, then the lines between them. */
const STYLE = `
  .node rect, .actor rect { stroke-width: 1px; }
  .node text, .actor text { letter-spacing: -0.005em; }
  .node[data-shape="diamond"] polygon, .node[data-shape="diamond"] path {
    fill: color-mix(in srgb, var(--accent) 14%, var(--_node-fill));
    stroke: color-mix(in srgb, var(--accent) 60%, var(--_node-fill));
    stroke-linejoin: round;
  }
  .node[data-shape="state-start"] circle, .node[data-shape="state-end"] circle { r: 9px; fill: var(--accent); stroke: none; }
  .node[data-shape="state-end"] circle:first-of-type { r: 11px; fill: none; stroke: var(--accent); stroke-width: 1.25px; }
  .edge { stroke-width: 1.25px; stroke-linecap: round; stroke-linejoin: round; }
  .edge-label rect { fill: var(--_node-fill); stroke: var(--_node-stroke); }
  .edge-label text { fill: var(--_text-sec); font-weight: 500; }
  .message line { stroke-width: 1.25px; }
  .message text { font-size: 12px; }
  marker path { fill: none; stroke: var(--_line); stroke-width: 1.2; stroke-linecap: round; stroke-linejoin: round; }
  .chart-line { stroke: var(--_node-stroke); stroke-width: 1px; opacity: .6; }
  .xychart-bar { stroke: none !important; }
  ${Array.from({ length: 8 }, (_, i) => `svg .xychart-bar.xychart-color-${i} { fill: color-mix(in srgb, var(--xychart-color-${i}) 82%, var(--bg)); }`).join('\n  ')}
  @media (prefers-reduced-motion: no-preference) {
    .edge[pathLength] { stroke-dasharray: 1; stroke-dashoffset: 1; animation: draw .7s var(--at, .2s) cubic-bezier(0.4, 0, 0.2, 1) forwards, appear .2s var(--at, .2s) both; }
    .node, .actor, .edge-label, .message, .xychart-dot { animation: rise .45s var(--at, 0s) cubic-bezier(0.2, 0.8, 0.2, 1) both; }
    path.xychart-bar { transform-box: fill-box; transform-origin: bottom; animation: grow .6s var(--at, 0s) cubic-bezier(0.2, 0.8, 0.2, 1) both; }
    @keyframes draw { to { stroke-dashoffset: 0; } }
    @keyframes appear { from { opacity: 0; } }
    @keyframes rise { from { opacity: 0; transform: translateY(4px); } }
    @keyframes grow { from { transform: scaleY(0); } }
  }
`;

/** An orthogonal route with its corners rounded, by up to `radius` or half the shorter side. */
export function roundedRoute(points: string, radius = 8): string {
  const all = points.trim().split(/\s+/).map(pair => pair.split(',').map(Number));
  // Clipping can leave a point a hair off its neighbour, which would read as a corner.
  const p = all.filter(([x, y], i) => !i || i === all.length - 1 || Math.hypot(x - all[i - 1][0], y - all[i - 1][1]) > 0.5);
  let d = `M${p[0].join(' ')}`;
  for (let i = 1; i < p.length - 1; i++) {
    const [[ax, ay], [x, y], [bx, by]] = [p[i - 1], p[i], p[i + 1]];
    // A small sidestep between two parallel runs reads as a kink; ease across it in one curve.
    if (i + 2 < p.length) {
      const [cx, cy] = p[i + 2];
      const into = Math.hypot(x - ax, y - ay);
      const out = Math.hypot(cx - bx, cy - by);
      const same = ((x - ax) * (cx - bx) + (y - ay) * (cy - by)) / (into * out) > 0.99;
      const reach = Math.min(radius * 2, into / 2, out / 2);
      if (same && Math.hypot(bx - x, by - y) < radius * 2 && reach > 0) {
        const [ux, uy] = [(x - ax) / into, (y - ay) / into];
        d += `L${x - ux * reach} ${y - uy * reach}C${x + ux * reach / 3} ${y + uy * reach / 3} ${bx - ux * reach / 3} ${by - uy * reach / 3} ${bx + ux * reach} ${by + uy * reach}`;
        i++;
        continue;
      }
    }
    const before = Math.hypot(ax - x, ay - y);
    const after = Math.hypot(bx - x, by - y);
    const r = Math.min(radius, before / 2, after / 2);
    if (!r) continue;
    d += `L${x + (ax - x) / before * r} ${y + (ay - y) / before * r}Q${x} ${y} ${x + (bx - x) / after * r} ${y + (by - y) / after * r}`;
  }
  return `${d}L${p[p.length - 1].join(' ')}`;
}

/**
 * Crop the canvas to what is drawn. The layout reserves room for edge labels it then places
 * elsewhere, which pushes a small diagram off centre, and charts carry a wide fixed margin.
 * Only ever shrinks, and leaves alone any drawing with shapes it cannot measure.
 */
export function fitToDrawing(svg: string, padding: number): string {
  const size = /viewBox="0 0 ([\d.]+) ([\d.]+)" width="[\d.]+" height="[\d.]+"/.exec(svg);
  if (!size) return svg;
  const [width, height] = [Number(size[1]), Number(size[2])];
  const drawn = svg.replace(/<defs>[\s\S]*?<\/defs>|<style>[\s\S]*?<\/style>/g, '');
  let box = { x: 0, y: 0, right: width, bottom: height };
  if (/data-xychart-colors/.test(svg)) {
    const ys = [...drawn.matchAll(/<text [^>]*?\by="([\d.]+)"/g)].map(match => Number(match[1]));
    if (!ys.length) return svg;
    box = { ...box, y: Math.min(...ys) - 22, bottom: Math.max(...ys) + 16 };
  } else {
    if (!/<polyline class="edge"/.test(drawn) || /<(?:path|ellipse|image|use)\b|\btransform=/.test(drawn)) return svg;
    const xs: number[] = [];
    const ys: number[] = [];
    const attr = (tag: string, name: string) => Number(new RegExp(`\\s${name}="(-?[\\d.]+)"`).exec(tag)?.[1] ?? 0);
    for (const [tag, kind] of drawn.matchAll(/<(rect|circle|line|polyline|polygon)\b[^>]*>/g)) {
      if (kind === 'rect') {
        xs.push(attr(tag, 'x'), attr(tag, 'x') + attr(tag, 'width'));
        ys.push(attr(tag, 'y'), attr(tag, 'y') + attr(tag, 'height'));
      } else if (kind === 'circle') {
        const r = attr(tag, 'r');
        xs.push(attr(tag, 'cx') - r, attr(tag, 'cx') + r);
        ys.push(attr(tag, 'cy') - r, attr(tag, 'cy') + r);
      } else if (kind === 'line') {
        xs.push(attr(tag, 'x1'), attr(tag, 'x2'));
        ys.push(attr(tag, 'y1'), attr(tag, 'y2'));
      } else for (const [x, y] of (/points="([^"]*)"/.exec(tag)?.[1] ?? '').trim().split(/\s+/).map(pair => pair.split(',').map(Number))) {
        xs.push(x);
        ys.push(y);
      }
    }
    if (!xs.length || [...xs, ...ys].some(n => !Number.isFinite(n))) return svg;
    box = { x: Math.min(...xs) - padding, y: Math.min(...ys) - padding, right: Math.max(...xs) + padding, bottom: Math.max(...ys) + padding };
  }
  const x = Math.max(0, box.x);
  const y = Math.max(0, box.y);
  // Whole pixels: WebKit truncates an image's natural size, which would shrink the drawing inside
  // its box and pull it away from the hotspots laid over it.
  const w = Math.ceil(Math.min(width, box.right) - x);
  const h = Math.ceil(Math.min(height, box.bottom) - y);
  return svg.replace(size[0], `viewBox="${x} ${y} ${w} ${h}" width="${w}" height="${h}"`);
}

/** Replace the renderer's field of grid dots with one hairline per value on the numeric axis. */
function chartLines(svg: string): string {
  const dots = [...svg.matchAll(/<circle cx="([\d.]+)" cy="([\d.]+)" r="1\.5" class="xychart-grid"\/>\n?/g)];
  if (!dots.length) return svg;
  const xs = dots.map(dot => Number(dot[1]));
  const ys = dots.map(dot => Number(dot[2]));
  const [x0, x1, y0, y1] = [Math.min(...xs), Math.max(...xs), Math.min(...ys), Math.max(...ys)];
  const ticks = [...svg.matchAll(/<text x="([\d.]+)" y="([\d.]+)" text-anchor="(end|middle)"[^>]*class="xychart-label">([^<]*)</g)];
  const numeric = (anchor: string) => {
    const side = ticks.filter(tick => tick[3] === anchor);
    return side.length > 1 && side.every(tick => /^-?[\d.,]+[kKMB%]?$/.test(tick[4])) ? side : null;
  };
  const rows = numeric('end');
  const lines = rows
    ? rows.map(tick => `<line class="chart-line" x1="${x0}" x2="${x1}" y1="${tick[2]}" y2="${tick[2]}"/>`)
    : (numeric('middle') ?? []).map(tick => `<line class="chart-line" x1="${tick[1]}" x2="${tick[1]}" y1="${y0}" y2="${y1}"/>`);
  const first = dots[0].index;
  const bare = svg.replace(/<circle [^>]*class="xychart-grid"\/>\n?/g, '');
  return bare.slice(0, first) + lines.join('') + bare.slice(first);
}

function style(svg: string) {
  let node = 0;
  let edge = 0;
  let bar = 0;
  const at = (step: number, base = 0) => `style="--at:${(base + Math.min(step, 12) * 0.06).toFixed(2)}s"`;
  return chartLines(svg)
    .replace(/@import url\([^)]*\);/, '')
    .replace('</style>', () => `${STYLE}</style>`)
    .replace(/(<g class="(?:node|actor)"[^>]*>\s*<rect[^>]*?) rx="[04]" ry="[04]"/g, '$1 rx="10" ry="10"')
    // Labels are drawn 30px tall around 11px text; trim them to a chip.
    .replace(/(<g class="edge-label"[^>]*>\s*<rect x="[^"]*") y="([^"]*)"( width="[^"]*") height="([^"]*)" rx="2" ry="2"/g,
      (_, head, y, width, height) => `${head} y="${Number(y) + 4}"${width} height="${Number(height) - 8}" rx="10" ry="10"`)
    .replace(/<polyline class="edge"([^>]*?) points="([^"]*)"/g, (_, attrs, points) =>
      `<path class="edge"${/data-style="solid"/.test(attrs) ? ' pathLength="1"' : ''} ${at(edge++, 0.2)}${attrs} d="${roundedRoute(points)}"`)
    // Slim open arrowheads in the line's own colour; the tip stays where the renderer put it.
    .replace(/(<marker id="arrowhead"[^>]*>\s*)<polygon[^>]*\/>/, '$1<path d="M2.7 .5 6.3 2.5 2.7 4.5"/>')
    .replace(/(<marker id="arrowhead-start"[^>]*>\s*)<polygon[^>]*\/>/, '$1<path d="M5.3 .5 1.7 2.5 5.3 4.5"/>')
    .replace(/(<marker id="seq-arrow"[^>]*markerWidth="([\d.]+)" markerHeight="([\d.]+)"[^>]*>\s*)<polygon[^>]*\/>/,
      (_, head, w, h) => `${head}<path d="M${w - 4.6} ${h / 2 - 2} ${w - 1} ${h / 2} ${w - 4.6} ${h / 2 + 2}"/>`)
    .replace(/<g class="(node|actor|message)"/g, (_, kind) => `<g ${kind === 'message' ? at(edge++, 0.25) : at(node++)} class="${kind}"`)
    .replace(/<path (d="[^"]*" class="xychart-bar )/g, (_, rest) => `<path ${at(bar++)} ${rest}`);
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

/** Dial's palette for the types drawn by Mermaid itself. */
function extendedTheme(theme: DiagramTheme) {
  const { bg, fg, muted, accent, surface, border, line } = THEMES[theme];
  const hues = theme === 'dark'
    ? ['#e3b341', '#6aa9e0', '#63bf8c', '#c48add', '#e5847a', '#a3b45c', '#7fb8b4', '#d79ab8']
    : ['#a87506', '#2f74b5', '#2b7d55', '#8a4fa8', '#b8433a', '#6b7a1f', '#2f7d78', '#a5507a'];
  const each = (name: string, value: (hue: string, i: number) => string) =>
    Object.fromEntries(hues.map((hue, i) => [`${name}${i}`, value(hue, i)]));
  return {
    darkMode: theme === 'dark', background: bg, primaryColor: surface, primaryTextColor: fg, primaryBorderColor: border,
    secondaryColor: surface, tertiaryColor: surface, lineColor: line, textColor: fg, titleColor: fg,
    ...each('git', hue => hue), ...each('gitBranchLabel', () => bg), ...each('cScale', hue => hue), ...each('cScaleLabel', () => bg),
    commitLabelColor: muted, commitLabelBackground: surface,
    taskBkgColor: hues[1], taskBorderColor: hues[1], taskTextColor: bg, taskTextLightColor: bg, taskTextDarkColor: fg, taskTextOutsideColor: fg,
    activeTaskBkgColor: theme === 'dark' ? '#6b5522' : '#ecd9a8', activeTaskBorderColor: accent, doneTaskBkgColor: border, doneTaskBorderColor: border,
    critBkgColor: hues[4], critBorderColor: hues[4], todayLineColor: hues[4],
    sectionBkgColor: surface, altSectionBkgColor: 'transparent', sectionBkgColor2: surface, gridColor: border,
    quadrant1Fill: surface, quadrant2Fill: bg, quadrant3Fill: surface, quadrant4Fill: bg,
    quadrant1TextFill: muted, quadrant2TextFill: muted, quadrant3TextFill: muted, quadrant4TextFill: muted,
    quadrantPointFill: accent, quadrantPointTextFill: fg, quadrantXAxisTextFill: muted, quadrantYAxisTextFill: muted,
    quadrantTitleFill: fg, quadrantInternalBorderStrokeFill: border, quadrantExternalBorderStrokeFill: border,
  };
}

// Mermaid configuration is global. Serialize the entire two-palette job so
// concurrent replies cannot change another render's theme during lazy imports.
let pending = Promise.resolve();
let nextDiagram = 0;
function extendedDiagram(source: string) {
  const job = pending.then(async () => {
    // Only plain diagram syntax: no configuration, markup, links or actions.
    // An axis arrow (`Low --> High`) is the one legitimate use of an angle bracket.
    const plain = source.replace(/^(\s*[xy]-axis\s[^<>\n]*?)-->/gm, '$1');
    if (source.length > 12000 || source.split('\n').length > 150 || /%%\s*\{|^\s*---|[<>]|\b(?:click|href|call)\s|url\s*\(|:\/\//im.test(plain)) {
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
          suppressErrorRendering: true, theme: 'base', themeVariables: extendedTheme(theme),
          themeCSS: `.grid .tick line { stroke: ${THEMES[theme].border}; }`,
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
    const padding = opaque ? 32 : LAYOUT.padding;
    return fitToDrawing(renderer!.renderMermaidSVG(spaced, { ...THEMES[theme], ...LAYOUT, padding, ...(opaque ? {} : { transparent: true }) }), padding);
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
    // Charts come at one large fixed size; hold them to the scale of the text around them.
    if (/data-xychart-colors/.test(svgs[theme])) { img.style.minWidth = '460px'; img.style.width = '620px'; }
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
