import assert from 'node:assert/strict';
import test from 'node:test';
import { buildResearchGraph, collectSessionResearch, layoutResearchGraph, traceProvenance } from './researchGraph.ts';

function sampleEvidence() {
  const rows = [
    {
      url: 'https://www.sqlite.org/wal.html',
      host: 'www.sqlite.org',
      title: 'Write-Ahead Logging',
      snippet: 'Readers do not block writers.',
      query: 'SQLite WAL',
      provider: 'exa',
      cached: false,
      branch: 'primary',
      locked: 'sqlite 3.46.1',
      claims: ['Concurrent reads work in WAL mode.'],
    },
    {
      url: 'https://example.org/nfs',
      host: 'example.org',
      title: 'WAL on NFS issues',
      snippet: 'Do not use WAL on network filesystems.',
      query: 'SQLite WAL NFS',
      provider: 'exa',
      cached: true,
      branch: 'counterevidence',
      locked: 'sqlite 3.46.1',
      claims: ['Concurrent reads work in WAL mode.'],
    },
  ];
  const evidence = {
    rows,
    label: '2 sources · Exa · Partly cached',
    notes: [],
    queries: ['SQLite WAL'],
    poweredByExa: true,
    changes: ['src/storage.rs'],
    checks: [{ label: 'cargo test wal', outcome: 'checkFailed' }],
    searches: 2,
  };
  return { evidence, rows };
}

test('buildResearchGraph links root, topics, sources, findings and local checks', () => {
  const { evidence, rows } = sampleEvidence();
  const graph = buildResearchGraph(evidence, rows);

  assert.deepEqual(graph.stats, {
    topics: 2,
    sources: 2,
    cited: 2,
    conflicts: 1,
    findings: 1,
    checks: 1,
    changes: 1,
  });

  assert.equal(graph.nodes.find(n => n.id === 'root')?.title, 'SQLite WAL');
  assert.ok(graph.nodes.some(n => n.id === 'topic:primary' && n.title === 'Specifications'));
  assert.ok(graph.nodes.some(n => n.id === 'topic:counterevidence' && n.title === 'Limitations'));
  assert.ok(graph.edges.some(e => e.from === 'src:https://www.sqlite.org/wal.html' && e.to === 'finding:0' && e.kind === 'supports'));
  assert.ok(graph.edges.some(e => e.from === 'src:https://example.org/nfs' && e.to === 'finding:0' && e.kind === 'conflicts'));
  assert.ok(graph.nodes.some(n => n.id === 'check:0' && n.tags[0]?.text === 'Failed'));
});

test('traceProvenance walks upstream and downstream chains', () => {
  const { evidence, rows } = sampleEvidence();
  const graph = buildResearchGraph(evidence, rows);
  const chain = traceProvenance('src:https://example.org/nfs', graph.edges);

  assert.ok(chain.nodeIds.has('root'));
  assert.ok(chain.nodeIds.has('topic:counterevidence'));
  assert.ok(chain.nodeIds.has('src:https://example.org/nfs'));
  assert.ok(chain.nodeIds.has('finding:0'));
  assert.ok(chain.nodeIds.has('check:0'));
  assert.equal(chain.nodeIds.has('topic:primary'), false);
});

test('layoutResearchGraph respects collapsed topics and filters', () => {
  const { evidence, rows } = sampleEvidence();
  const graph = buildResearchGraph(evidence, rows);

  const collapsed = layoutResearchGraph(graph, new Set(['topic:counterevidence']), 'all');
  assert.equal(collapsed.visibleNodes.some(n => n.id === 'src:https://example.org/nfs'), false);
  assert.equal(collapsed.visibleNodes.some(n => n.id === 'src:https://www.sqlite.org/wal.html'), true);

  const conflictsOnly = layoutResearchGraph(graph, new Set(), 'conflicts');
  assert.equal(conflictsOnly.visibleNodes.filter(n => n.kind === 'source').length, 1);
  assert.equal(conflictsOnly.visibleNodes.find(n => n.kind === 'source')?.id, 'src:https://example.org/nfs');
});

test('collectSessionResearch aggregates searches across turns and tracks live state', () => {
  assert.deepEqual(collectSessionResearch([]), {
    evidence: null,
    live: false,
    runningQueries: [],
    failedCount: 0,
    turnsWithSearch: 0,
  });

  const entries = [
    { kind: 'user', key: 'u1', text: 'first question' },
    {
      kind: 'tool',
      key: 't1',
      label: 'Search web',
      activity: 'webSearch',
      target: 'SQLite WAL',
      tone: null,
      check: false,
      state: 'succeeded',
      progress: null,
      input: null,
      output: null,
      search: {
        provider: 'exa',
        note: null,
        cached: false,
        intent: 'research',
        results: [{ title: 'Old title', url: 'https://www.sqlite.org/wal.html', snippet: 'Old snippet' }],
      },
    },
    { kind: 'user', key: 'u2', text: 'follow up' },
    {
      kind: 'tool',
      key: 't2',
      label: 'Search web',
      activity: 'webSearch',
      target: 'SQLite WAL',
      tone: null,
      check: false,
      state: 'succeeded',
      progress: null,
      input: null,
      output: null,
      search: {
        provider: 'exa',
        note: null,
        cached: true,
        intent: 'research',
        results: [
          { title: 'Fresh title', url: 'https://www.sqlite.org/wal.html', snippet: 'Fresh snippet' },
          { title: 'NFS caveat', url: 'https://example.org/nfs', snippet: 'Avoid NFS.' },
        ],
      },
    },
    {
      kind: 'tool',
      key: 't3',
      label: 'Search web',
      activity: 'webSearch',
      target: 'SQLite checkpoint',
      tone: null,
      check: false,
      state: 'failed',
      progress: null,
      input: null,
      output: null,
    },
    {
      kind: 'tool',
      key: 't4',
      label: 'Search web',
      activity: 'webSearch',
      target: 'SQLite busy_timeout',
      tone: null,
      check: false,
      state: 'running',
      progress: null,
      input: null,
      output: null,
    },
  ];

  const result = collectSessionResearch(entries);
  assert.equal(result.live, true);
  assert.deepEqual(result.runningQueries, ['SQLite busy_timeout']);
  assert.equal(result.failedCount, 1);
  assert.equal(result.turnsWithSearch, 2);
  assert.equal(result.evidence?.rows.length, 2);
  // Newest retrieval wins for repeated URLs.
  assert.equal(result.evidence?.rows.find(r => r.url === 'https://www.sqlite.org/wal.html')?.title, 'Fresh title');
});
