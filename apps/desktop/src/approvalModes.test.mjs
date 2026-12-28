import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { APPROVAL_MODES, approvalMode } from './approvalModes.ts';

test('approval names match the engine settings', () => {
  const schema = readFileSync(new URL('../../../crates/dial-llm/src/config/schema.rs', import.meta.url), 'utf8');
  const block = schema.match(/const APPROVAL: EnumValues = &\[([\s\S]*?)\];/)[1];
  const engine = Object.fromEntries([...block.matchAll(/\("(\w+)", "([^"]+)"\)/g)].map(m => [m[1], m[2]]));
  assert.equal(Object.keys(engine).length, 5);
  for (const [mode, label] of Object.entries(engine)) assert.equal(approvalMode(mode)?.label, label, mode);
});

test('YOLO is named when active but is not offered as a choice', () => {
  assert.ok(approvalMode('yolo').detail);
  assert.ok(!APPROVAL_MODES.some(m => m.mode === 'yolo'));
  assert.equal(approvalMode(null), null);
});
