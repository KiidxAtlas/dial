import type { Entry, ToolEntry } from './types';
import { researchEvidence, type ResearchSource } from './webSearch.ts';

type Evidence = NonNullable<ReturnType<typeof researchEvidence>>;

export type ResearchNodeKind = 'root' | 'topic' | 'source' | 'finding' | 'check';
export type ResearchEdgeKind = 'branch' | 'source' | 'supports' | 'conflicts' | 'check';

export interface ResearchGraphNode {
  id: string;
  kind: ResearchNodeKind;
  title: string;
  subtitle: string;
  parentId?: string;
  source?: ResearchSource;
  checkOutcome?: string;
  queries?: string[];
  tags: { text: string; tone?: 'ok' | 'warn' | 'bad' }[];
  count?: number;
  cited?: boolean;
  conflict?: boolean;
  cached?: boolean;
  provider?: string | null;
  locked?: string | null;
  claim?: string;
  linkedSourceIds?: string[];
}

export interface ResearchGraphEdge {
  from: string;
  to: string;
  kind: ResearchEdgeKind;
  key: string;
}

export interface ResearchGraphStats {
  topics: number;
  sources: number;
  cited: number;
  conflicts: number;
  findings: number;
  checks: number;
  changes: number;
}

export interface ResearchGraph {
  nodes: ResearchGraphNode[];
  edges: ResearchGraphEdge[];
  stats: ResearchGraphStats;
  locks: string[];
}

export interface NodeBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

const BRANCH_LABELS: Record<string, string> = {
  primary: 'Specifications',
  implementations: 'Examples',
  counterevidence: 'Limitations',
  research: 'Research',
  similar: 'Related',
  general: 'Sources',
};

export function topicLabel(key: string): string {
  return BRANCH_LABELS[key] || key;
}

export function isConflictSource(row: ResearchSource): boolean {
  return row.relation === 'conflicts' || row.branch === 'counterevidence';
}

export function buildResearchGraph(
  evidence: Evidence,
  rows: readonly ResearchSource[],
  options: { citations?: ReadonlyMap<string, string[]>; live?: boolean } = {},
): ResearchGraph {
  const nodes: ResearchGraphNode[] = [];
  const edges: ResearchGraphEdge[] = [];
  const pushEdge = (from: string, to: string, kind: ResearchEdgeKind) => {
    const key = `${from}->${to}`;
    edges.push({ from, to, kind, key });
  };

  const locks = [...new Set(rows.flatMap(r => r.locked ? [r.locked] : []))];
  const rootTitle = evidence.queries[0] || (rows.length ? 'Research investigation' : 'Searching…');
  const rootTags: ResearchGraphNode['tags'] = locks.slice(0, 2).map(text => ({ text }));
  if (evidence.poweredByExa) rootTags.unshift({ text: 'Exa' });

  const rootId = 'root';
  nodes.push({
    id: rootId,
    kind: 'root',
    title: rootTitle,
    subtitle: evidence.changes.length
      ? `${evidence.changes.length} changed ${evidence.changes.length === 1 ? 'path' : 'paths'} in this turn`
      : options.live
        ? 'Live investigation in progress'
        : evidence.label,
    tags: rootTags,
    queries: evidence.queries,
  });

  // Group sources into topics
  const topicBuckets = new Map<string, ResearchSource[]>();
  for (const row of rows) {
    const key = row.branch || row.intent || 'general';
    if (!topicBuckets.has(key)) topicBuckets.set(key, []);
    topicBuckets.get(key)!.push(row);
  }

  let citedCount = 0;
  let conflictCount = 0;
  const sourceIdByUrl = new Map<string, string>();
  const findingSources = new Map<string, { id: string; conflict: boolean }[]>();

  for (const [key, bucket] of topicBuckets) {
    const topicId = `topic:${key}`;
    const topicQueries = [...new Set(bucket.map(r => r.query).filter(Boolean))];
    const topicConflicts = bucket.filter(isConflictSource).length;
    const topicTags: ResearchGraphNode['tags'] = [];
    if (topicConflicts > 0) topicTags.push({ text: 'Conflict', tone: 'bad' });
    else if (key === 'primary') topicTags.push({ text: 'Primary', tone: 'ok' });

    nodes.push({
      id: topicId,
      kind: 'topic',
      title: topicLabel(key),
      subtitle: topicQueries[0] || `${bucket.length} retrieved`,
      parentId: rootId,
      queries: topicQueries,
      count: bucket.length,
      conflict: topicConflicts > 0,
      tags: topicTags,
    });
    pushEdge(rootId, topicId, 'branch');

    for (const row of bucket) {
      const sourceId = `src:${row.url}`;
      sourceIdByUrl.set(row.url, sourceId);
      const cited = !!(options.citations?.has(row.url) || row.claims?.length);
      const conflict = isConflictSource(row);
      if (cited) citedCount++;
      if (conflict) conflictCount++;

      const tags: ResearchGraphNode['tags'] = [];
      if (row.provider) tags.push({ text: row.provider === 'exa' ? 'Exa' : row.provider });
      if (cited) tags.push({ text: 'Cited', tone: 'ok' });
      if (conflict) tags.push({ text: 'Limit', tone: 'warn' });
      if (row.cached) tags.push({ text: 'Cached' });

      nodes.push({
        id: sourceId,
        kind: 'source',
        title: row.title || row.host,
        subtitle: row.snippet || row.query || row.host,
        parentId: row.parentId && sourceIdByUrl.has(row.parentId) ? row.parentId : topicId,
        source: row,
        tags,
        cited,
        conflict,
        cached: row.cached,
        provider: row.provider,
        locked: row.locked,
      });
      const parentEdgeFrom = row.parentId && sourceIdByUrl.has(row.parentId) ? row.parentId : topicId;
      pushEdge(parentEdgeFrom, sourceId, conflict ? 'conflicts' : 'source');

      for (const claim of row.claims ?? []) {
        if (!findingSources.has(claim)) findingSources.set(claim, []);
        findingSources.get(claim)!.push({ id: sourceId, conflict });
      }
    }
  }

  // Synthesized findings wired to their citing sources
  let findingIdx = 0;
  for (const [claim, linked] of findingSources) {
    const findingId = `finding:${findingIdx++}`;
    const hasConflict = linked.some(l => l.conflict);
    nodes.push({
      id: findingId,
      kind: 'finding',
      title: claim,
      subtitle: `${linked.length} linked ${linked.length === 1 ? 'source' : 'sources'}`,
      claim,
      linkedSourceIds: linked.map(l => l.id),
      conflict: hasConflict,
      tags: [{ text: hasConflict ? 'Verify limit' : 'Cited', tone: hasConflict ? 'warn' : 'ok' }],
    });
    for (const item of linked) {
      pushEdge(item.id, findingId, item.conflict ? 'conflicts' : 'supports');
    }
  }

  // Local check receipts
  const checkLabels: Record<string, { text: string; tone?: 'ok' | 'warn' | 'bad' }> = {
    checkPassed: { text: 'Passed', tone: 'ok' },
    checkFailed: { text: 'Failed', tone: 'bad' },
    checkReused: { text: 'Reused', tone: 'warn' },
    checkIncomplete: { text: 'Incomplete', tone: 'warn' },
  };
  evidence.checks.forEach((check, i) => {
    const checkId = `check:${i}`;
    const status = checkLabels[check.outcome ?? ''] ?? { text: 'Check' };
    nodes.push({
      id: checkId,
      kind: 'check',
      title: check.label,
      subtitle: 'Local check receipt in this turn',
      checkOutcome: check.outcome ?? undefined,
      tags: [status],
    });
    const anchor = findingIdx > 0 ? 'finding:0' : rootId;
    pushEdge(anchor, checkId, 'check');
  });

  return {
    nodes,
    edges,
    locks,
    stats: {
      topics: topicBuckets.size,
      sources: rows.length,
      cited: citedCount,
      conflicts: conflictCount,
      findings: findingIdx,
      checks: evidence.checks.length,
      changes: evidence.changes.length,
    },
  };
}

export interface SessionResearch {
  evidence: Evidence | null;
  live: boolean;
  runningQueries: string[];
  failedCount: number;
  turnsWithSearch: number;
}

/** Aggregate web search receipts, checks, and edits across the active conversation.
 * Reuses `researchEvidence` with newest entries first so the latest retrieval wins. */
export function collectSessionResearch(entries: readonly Entry[]): SessionResearch {
  const tools: ToolEntry[] = [];
  const runningQueries: string[] = [];
  let failedCount = 0;
  let turnsWithSearch = 0;
  let turnSawSearch = false;

  for (const entry of entries) {
    if (entry.kind === 'user') {
      turnSawSearch = false;
      continue;
    }
    if (entry.kind !== 'tool') continue;
    tools.push(entry);
    if (entry.activity === 'webSearch') {
      if (!turnSawSearch) {
        turnsWithSearch++;
        turnSawSearch = true;
      }
      if (entry.state === 'running') {
        const target = entry.target.trim();
        if (target) runningQueries.push(target);
      } else if (entry.state === 'failed') {
        failedCount++;
      }
    }
  }

  const evidence = tools.length ? researchEvidence([...tools].reverse()) : null;
  const live = tools.some(t => t.activity === 'webSearch' && t.state === 'running');
  return { evidence, live, runningQueries, failedCount, turnsWithSearch };
}

/** Trace full upstream and downstream provenance from any selected node. */
export function traceProvenance(nodeId: string, edges: readonly ResearchGraphEdge[]) {
  const nodeIds = new Set<string>([nodeId]);
  const edgeKeys = new Set<string>();

  const up = [nodeId];
  while (up.length) {
    const cur = up.shift()!;
    for (const edge of edges) {
      if (edge.to === cur) {
        edgeKeys.add(edge.key);
        if (!nodeIds.has(edge.from)) {
          nodeIds.add(edge.from);
          up.push(edge.from);
        }
      }
    }
  }

  const down = [nodeId];
  while (down.length) {
    const cur = down.shift()!;
    for (const edge of edges) {
      if (edge.from === cur) {
        edgeKeys.add(edge.key);
        if (!nodeIds.has(edge.to)) {
          nodeIds.add(edge.to);
          down.push(edge.to);
        }
      }
    }
  }

  return { nodeIds, edgeKeys };
}

/** Compute deterministic 4-column positions with zero jitter as nodes grow. */
export function layoutResearchGraph(
  graph: ResearchGraph,
  collapsedTopics: ReadonlySet<string>,
  filter: 'all' | 'cited' | 'conflicts' | 'exa' = 'all',
) {
  const visibleIds = new Set<string>();
  const matchesFilter = (n: ResearchGraphNode) => {
    if (n.kind !== 'source') return true;
    if (n.parentId && collapsedTopics.has(n.parentId)) return false;
    if (filter === 'cited') return !!n.cited;
    if (filter === 'conflicts') return !!n.conflict;
    if (filter === 'exa') return n.provider === 'exa';
    return true;
  };

  for (const node of graph.nodes) {
    if (matchesFilter(node)) visibleIds.add(node.id);
  }

  const visibleNodes = graph.nodes.filter(n => visibleIds.has(n.id));
  const visibleEdges = graph.edges.filter(e => visibleIds.has(e.from) && visibleIds.has(e.to));

  const X = { root: 20, topic: 248, source: 454, finding: 708 };
  const positions = new Map<string, NodeBox>();
  const topics = visibleNodes.filter(n => n.kind === 'topic');
  const sourceH = 122;
  const sourceGap = 14;
  const topicGap = 22;
  let cursorY = 44;

  for (const topic of topics) {
    const kids = visibleNodes.filter(n => n.kind === 'source' && n.parentId === topic.id);
    const startY = cursorY;
    if (!kids.length) {
      positions.set(topic.id, { x: X.topic, y: startY, w: 168, h: 92 });
      cursorY += 92 + topicGap;
    } else {
      let sy = startY;
      for (const s of kids) {
        positions.set(s.id, { x: X.source, y: sy, w: 214, h: sourceH });
        sy += sourceH + sourceGap;
      }
      const blockH = sy - sourceGap - startY;
      positions.set(topic.id, { x: X.topic, y: startY + Math.max(0, (blockH - 92) / 2), w: 168, h: 92 });
      cursorY = sy - sourceGap + topicGap;
    }
  }

  const root = visibleNodes.find(n => n.kind === 'root');
  if (root) {
    const totalH = Math.max(120, cursorY - topicGap - 44);
    positions.set(root.id, { x: X.root, y: 44 + Math.max(0, (totalH - 118) / 2), w: 192, h: 118 });
  }

  const rightCol = visibleNodes.filter(n => n.kind === 'finding' || n.kind === 'check');
  let fy = 48;
  for (const item of rightCol) {
    const sources = (item.linkedSourceIds ?? []).map(id => positions.get(id)).filter((b): b is NodeBox => !!b);
    const targetY = sources.length
      ? sources.reduce((sum, b) => sum + b.y + b.h / 2, 0) / sources.length - 52
      : fy;
    const y = Math.max(fy, targetY);
    positions.set(item.id, { x: X.finding, y, w: 218, h: 104 });
    fy = y + 104 + 16;
  }

  const boxes = [...positions.values()];
  const width = Math.max(...boxes.map(b => b.x + b.w), 940) + 28;
  const height = Math.max(...boxes.map(b => b.y + b.h), 240) + 28;
  const headers = [
    { label: 'Question', x: X.root },
    { label: 'Topics', x: X.topic },
    { label: 'Sources', x: X.source },
    ...(rightCol.length ? [{ label: 'Findings & checks', x: X.finding }] : []),
  ];

  return { visibleNodes, visibleEdges, positions, width, height, headers };
}
