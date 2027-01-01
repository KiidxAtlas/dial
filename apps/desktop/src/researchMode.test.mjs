import assert from 'node:assert/strict';
import test from 'node:test';
import { researchDraft, researchModes, researchPrefix } from './researchMode.ts';

test('research draft round-trips the exact topic and turn controls without consuming edits', () => {
  const topic = '  Compare versions\n\n  Include 2.x\n';
  for (const mode of researchModes) {
    for (const single of [true, false]) {
      for (const ask of [true, false]) {
        const prefix = researchPrefix(mode, single, ask);
        const draft = researchDraft(prefix + topic);
        assert.ok(prefix.startsWith(`[Dial Research: ${mode.name === 'Ambient' ? 'Auto' : mode.name}]`));
        assert.equal(draft.mode, mode);
        assert.equal(draft.topic, topic);
        assert.equal(draft.ask, ask);
        if (mode.calls > 1) assert.equal(draft.single, single);
        const edited = prefix.replace(']', '] Cite dates.') + topic;
        assert.equal(researchDraft(edited).topic, edited);
      }
    }
  }
});
