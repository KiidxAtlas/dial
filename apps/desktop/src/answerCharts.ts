// Small, strict Mermaid subsets not handled by beautiful-mermaid. Reject the whole
// preview on unsupported syntax rather than silently omitting data from the chart.
export interface ChartData { title: string; columns: string[]; rows: string[][] }
interface Palette { fg: string; bg: string; accent: string }
const colors = ['#3687ce', '#d18b32', '#319984', '#aa72c6', '#dc6464', '#829840', '#6384ab', '#ca719c'];
function requireChart(ok: unknown): asserts ok {
  if (!ok) throw new Error('Unsupported chart data');
}

export function answerChart(source: string) {
  const lines = source.split(/\r?\n/).filter(line => line.trim() && !line.trimStart().startsWith('%%'));
  const header = lines.shift()?.trim() ?? '';
  const kind = header.split(/\s/)[0];
  if (!['pie', 'timeline', 'mindmap'].includes(kind)) return;
  const pie = kind === 'pie';
  const tree = kind === 'mindmap';
  const match = pie ? /^pie(?:\s+showData)?(?:\s+title\s+(.+))?$/.exec(header) : null;
  requireChart(match || header === kind);
  const data: ChartData = { title: match?.[1] ?? '', columns: pie ? ['Category', 'Value', 'Share'] : tree ? ['Parent', 'Topic'] : ['Period', 'Event'], rows: [] };
  const { rows } = data;
  const parents: number[] = [];
  const stack: number[] = [];
  const depths: number[] = [];
  const indents: number[] = [];
  let period = '';
  for (const raw of lines) {
    const line = raw.trim();
    if (!tree && /^title\s+/.test(line)) {
      requireChart(!data.title && !rows.length);
      data.title = line.slice(6).trim();
    } else if (pie) {
      const entry = /^"([^"]+)"\s*:\s*(\d+(?:\.\d+)?)$/.exec(line);
      requireChart(entry && entry[1].trim() && !rows.some(row => row[0] === entry[1]));
      rows.push([entry[1], entry[2]]);
    } else if (tree) {
      const indent = raw.length - raw.trimStart().length;
      requireChart(!raw.includes('\t') && !/^(?:class |:::|::icon)/.test(line));
      while (indents.length && indent <= indents.at(-1)!) {
        indents.pop(); stack.pop();
      }
      requireChart((!rows.length || stack.length) && stack.length <= 6);
      const parent = stack.at(-1) ?? -1;
      const label = /^(?:\w+)?\(\((.+)\)\)$/.exec(line)?.[1] ?? line;
      parents.push(parent);
      depths.push(stack.length);
      stack.push(rows.length);
      indents.push(indent);
      rows.push([rows[parent]?.[1] ?? '—', label]);
    } else {
      const [when, ...events] = line.split(/\s*:\s+/);
      requireChart(events.length && !/^section\s/.test(when));
      period = when || period;
      requireChart(period);
      for (const event of events) rows.push([period, event]);
    }
    requireChart(rows.length <= (pie ? colors.length : 40));
  }
  requireChart(rows.length && data.title.length <= 100 && rows.every(row => row.every(cell => cell.length <= 120)));
  const total = pie ? rows.reduce((sum, row) => sum + Number(row[1]), 0) : 0;
  if (pie) {
    requireChart(total > 0 && Number.isFinite(total));
    for (const row of rows) row.push(`${+(Number(row[1]) / total * 100).toFixed(1)}%`);
  }

  // Measure once for both palettes and the enlarged view. Long labels scroll
  // with the existing viewer rather than shrinking all the other text.
  const context = document.createElement('canvas').getContext('2d')!;
  context.font = '600 15px system-ui';
  const measure = (s: string) => Math.ceil(context.measureText(s).width);
  const top = data.title ? 44 : 12;
  const height = top + Math.max(pie ? 154 : 0, rows.length * 36) + 12;
  const start = pie ? 174 : tree ? 24 : Math.max(...rows.map(row => measure(row[0]))) + 48;
  const x = (i: number) => start + (depths[i] ?? 0) * 24;
  const y = (i: number) => (height + top - 12 - rows.length * 36) / 2 + 18 + i * 36;
  const width = Math.max(280, measure(data.title) + 32, ...rows.map((row, i) =>
    x(i) + (pie ? measure(row[0]) + 82 : measure(row[1])) + 22));
  function draw(theme: Palette, opaque = false) {
    const text = (left: number, baseline: number, value: string, bold = false) => {
      const escaped = value.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
      return `<text x="${left}" y="${baseline + 5}" font-weight="${bold ? 600 : 400}">${escaped}</text>`;
    };
    let svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" font-family="system-ui" font-size="15" fill="${theme.fg}">`;
    if (opaque) svg += `<rect width="100%" height="100%" fill="${theme.bg}"/>`;
    if (data.title) svg += text(14, 20, data.title, true);
    let offset = 0;
    rows.forEach(([key, value, share], i) => {
      if (pie) {
        const portion = Number(value) / total * 100;
        const cy = (height + top - 12) / 2;
        if (portion) svg += `<circle cx="82" cy="${cy}" r="35" fill="none" stroke="${colors[i]}" stroke-width="70" pathLength="100" stroke-dasharray="${portion} 100" stroke-dashoffset="${-offset}" transform="rotate(-90 82 ${cy})"/>`;
        offset += portion;
        svg += `<circle cx="${start - 8}" cy="${y(i)}" r="5" fill="${colors[i]}"/>`;
        svg += text(start + 6, y(i), key) + text(width - 76, y(i), share, true);
      } else {
        const parent = tree ? parents[i] : i - 1;
        if (parent >= 0) svg += `<path d="M${x(parent) - 10} ${y(parent) + 5} V${y(i)} H${x(i) - 10}" fill="none" stroke="${theme.accent}" opacity=".6"/>`;
        if (!tree && rows[i - 1]?.[0] !== key) svg += text(12, y(i), key, true);
        svg += `<circle cx="${x(i) - 10}" cy="${y(i)}" r="4" fill="${theme.accent}"/>`;
        svg += text(x(i) + 4, y(i), value, tree && !i);
      }
    });
    return svg + '</svg>';
  }
  return { data, draw };
}
