import test from 'node:test';
import assert from 'node:assert/strict';
import { impactHints } from './projectUnderstanding.ts';

test('impact hints report only recorded citations and components for changed paths', () => {
  const report = {
    synthesis: {
      status: 'fresh',
      sections: [
        { id: 's1', kind: 'overview', title: 'Routing', summary: '...', status: 'stale', sources: [{ path: 'src/router.rs', digest: 'abc' }] },
      ],
      unknowns: [],
    },
    findings: [
      { topic: 'Rate limiter', summary: '...', status: 'fresh', source_status: 'unchanged', behavior_status: 'verified', sources: [{ path: 'src/router.rs', digest: 'abc' }] },
    ],
    files: [
      { path: 'src/router.rs', outline: '...', status: 'fresh' },
    ],
    coverage_partial: false,
    indexed_files: 1,
    saved_findings: 1,
    architecture: {
      summary: '...',
      components: [{ area: 'HTTP Server', status: 'fresh', representative_files: ['src/router.rs'] }],
      gaps: [],
    },
  };

  const hints = impactHints(report, ['src/router.rs', 'src/unrelated.rs', 'src/router.rs']);
  assert.equal(hints.length, 1);
  assert.deepEqual(hints[0], {
    changedPath: 'src/router.rs',
    components: ['HTTP Server'],
    citingFindings: ['Rate limiter'],
    citingSections: ['Routing'],
    needsReviewCount: 1,
  });
});
