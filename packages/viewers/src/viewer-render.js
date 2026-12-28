// Turns one session record into an element. Page content is only ever set as text, never as HTML.
// Records that are not part of the conversation are marked `internal`: "Show raw records" reveals them.
const toolNames = new Map();
function node(tag, className, text) {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (text !== undefined) el.textContent = text;
  return el;
}
function folded(label, body) {
  const el = node('details');
  el.append(node('summary', '', label), body);
  return el;
}
/** Plain text with fenced code blocks and `inline code`; other Markdown stays as written. */
function richText(text) {
  const out = [];
  const parts = text.split(/^```[^\n]*\n([\s\S]*?)(?:^```[ \t]*$|(?![\s\S]))/m);
  parts.forEach((part, i) => {
    if (i % 2) { out.push(node('pre', '', part.replace(/\n$/, ''))); return; }
    const trimmed = part.replace(/^\n+|\s+$/g, '');
    if (!trimmed) return;
    const block = node('div', 'text');
    trimmed.split(/`([^`\n]+)`/).forEach((piece, at) => { if (piece) block.append(at % 2 ? node('code', '', piece) : piece); });
    out.push(block);
  });
  return out;
}
function contentText(content) {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content)) return '';
  return content.map(part => typeof part === 'string' ? part : typeof part?.text === 'string' ? part.text
    : /image/.test(part?.type ?? '') ? '[Image]' : /audio/.test(part?.type ?? '') ? '[Audio]' : '').filter(Boolean).join('\n\n');
}
function prettyArguments(value) {
  if (typeof value !== 'string') return JSON.stringify(value ?? {}, null, 2);
  try { return JSON.stringify(JSON.parse(value), null, 2); } catch { return value; }
}
function renderNotice(kind, message) {
  return node('article', kind === 'Error' ? 'notice failed' : 'notice', `${kind}: ${message}`);
}
function renderEntry(entry) {
  const message = entry?.message && typeof entry.message === 'object' ? entry.message : entry;
  const raw = () => {
    const el = node('article', 'internal');
    el.append(folded(`Record: ${entry?.type || message?.role || 'unknown'}`, node('pre', '', JSON.stringify(entry, null, 2))));
    return el;
  };
  if (entry?.type === 'placeholder') return renderNotice('Notice', entry.note || 'entry not available');
  if (entry?.type === 'compaction' && typeof entry.summary === 'string') {
    const el = node('article', 'notice');
    const body = node('div'); body.append(...richText(entry.summary));
    el.append(folded('Earlier messages were summarized', body));
    return el;
  }
  if (!message || typeof message !== 'object' || message.patch || message.dial_companion_notice === true) return raw();
  const text = contentText(message.content);
  if (message.role === 'user') {
    if (!text.trim()) return raw();
    const el = node('article', 'user'); el.append(...richText(text)); return el;
  }
  if (message.role === 'assistant') {
    const calls = Array.isArray(message.tool_calls) ? message.tool_calls : [];
    if (!text.trim() && !calls.length) return raw();
    const el = node('article', 'assistant');
    if (text.trim()) el.append(node('p', 'who', 'Dial'), ...richText(text));
    for (const call of calls) {
      const name = call?.function?.name || call?.name || 'tool';
      if (call?.id) toolNames.set(call.id, name);
      el.append(folded(`Used ${name}`, node('pre', '', prettyArguments(call?.function?.arguments ?? call?.arguments))));
    }
    return el;
  }
  if (message.role === 'tool') {
    const el = node('article', 'tool');
    const name = message.name || toolNames.get(message.tool_call_id);
    el.append(folded(name ? `Result from ${name}` : 'Tool result', node('pre', '', text || 'No output')));
    return el;
  }
  return raw();
}
document.querySelector('#raw')?.addEventListener('change', event => document.body.classList.toggle('show-internal', event.target.checked));
