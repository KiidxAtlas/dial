import { snapshot } from './bridge';
import { ask } from './confirmation';
import { openType, refreshTypes, typeApi } from './savedTypes';
import type { OpenSnapshot } from './types';
import { webLayout, webOrigin, webRows, type WebResult } from './typeWorkspace';

function checkContext(snap: OpenSnapshot) {
  const now = snapshot.value;
  if (now?.workspace?.root !== snap.workspace.root || now.sessionId !== snap.sessionId || now.engineId !== snap.engineId) {
    throw Error('The project or chat changed. Reopen the search to save it.');
  }
}

/** Append only. Types owns validation, originals, history and change events. */
export async function appendWebRows(id: string, snap: OpenSnapshot, query: string, rows: WebResult[], includeClaims = true) {
  const workspace = snap.workspace.root, sessionId = snap.sessionId;
  const saved = new Date().toISOString();
  const text = [`# ${query}`, `Saved ${saved}`, ...rows.map(r =>
    [`## ${r.title}`, r.url, `Query: ${r.query ?? query}`, `${r.provider || 'Search'}${r.cached ? ' (cached)' : ''}${r.intent ? ` · ${r.intent}` : ''}`,
      ...(r.locked ? [`Locked: ${r.locked}`] : []),
      r.snippet ?? '', ...(r.claims?.length ? ['Citing claims (unverified):', ...r.claims] : [])].join('\n'))].join('\n\n');
  let added = 0;
  try {
    checkContext(snap);
    await typeApi.preserve(id, { workspace, sessionId, text, images: [] });
    for (const row of rows) {
      checkContext(snap);
      const fields = { title: row.title || row.url, url: row.url, snippet: row.snippet ?? '',
        ...(includeClaims && row.claims?.length ? { claims: row.claims.join('\n\n') } : {}),
        provider: `${row.provider || 'Search'}${row.cached ? ' (cached)' : ''}`, saved: saved.slice(0, 10) };
      await typeApi.addItem(id, fields, { workspace, sessionId, text: webOrigin(query, row) }, false);
      added++;
    }
  } catch (failure) {
    throw Error(`Added ${added} of ${rows.length} sources. Check the collection before retrying. ${failure}`);
  }
}

export async function keepWebCollection(snap: OpenSnapshot, query: string, results: readonly WebResult[]): Promise<void> {
  const rows = webRows(results);
  if (!rows.length || !query.trim()) throw Error('No query or usable web links to keep.');
  const location = await typeApi.location();
  checkContext(snap);
  const where = location.saveIn === 'app' ? 'in Dial (visible across projects)' : `in ${snap.workspace.root}`;
  const details = [rows.some(r => r.locked) && 'dependency versions', rows.some(r => r.claims?.length) && 'unverified claims from the answer', 'chat provenance'].filter(Boolean);
  if (!await ask(`Create a collection ${where}?\n\n${query}\n\nKeep ${rows.length} distinct web ${rows.length === 1 ? 'link' : 'links'} with excerpts, search details and ${details.join(', ')}. No new search will run.`,
    { title: 'Keep as a Type', okLabel: 'Keep collection' })) return;
  const current = await typeApi.location();
  checkContext(snap);
  if (current.saveIn !== location.saveIn || current.project !== location.project) throw Error('Type location changed. Review again.');
  const def = await typeApi.create({ ...webLayout, name: query, icon: '◈' });
  try { await appendWebRows(def.id, snap, query, rows); }
  finally { await refreshTypes(); }
  checkContext(snap);
  await openType(def.id);
}
