import test from 'node:test';
import assert from 'node:assert/strict';
import { identityMarks, promptKey } from './identityTurns.ts';

const lead = {
  id: 'frontend-lead',
  name: 'Frontend Lead',
  icon: '✦',
  accent: '#14b8a6',
  prompt: promptKey('Add a dark mode toggle'),
  sources: [
    { kind: 'agents', label: 'AGENTS.md', path: null, inContext: true },
    { kind: 'file', label: 'design-system.pdf', path: '/id/files/f1-design-system.pdf', inContext: false },
    { kind: 'file', label: 'unused.pdf', path: '/id/files/f2-unused.pdf', inContext: false },
    { kind: 'link', label: 'vuejs.org/guide', path: '/id/links/l1.md', inContext: true },
  ],
};
const user = (text) => ({ kind: 'user', text, images: 0 });
const said = (text) => ({ kind: 'assistant', text, reasoning: '', streaming: false, abandoned: false });
const read = (target) => ({ kind: 'tool', key: target, label: 'read', target, tone: null, check: false, state: 'done', progress: null, input: null, output: null, changedPaths: [], images: [], facts: [] });

test('labels the answer and lists in-context sources plus files the turn read', () => {
  const entries = [user('hi'), said('hello'), user('Add a  dark mode toggle\n'), said('Looking.'), read('/id/files/f1-design-system.pdf'), said('Done.')];
  const marks = identityMarks(entries, [lead], false);
  assert.equal(marks.has(1), false, 'a prompt sent without an Identity gets nothing');
  assert.deepEqual(marks.get(3), { turn: lead, label: true, drewOn: null });
  assert.equal(marks.get(5).label, false);
  assert.deepEqual(marks.get(5).drewOn.map((s) => s.label), ['AGENTS.md', 'design-system.pdf', 'vuejs.org/guide']);
});

test('a running turn shows the name but not yet what it drew on', () => {
  const marks = identityMarks([user('Add a dark mode toggle'), said('Working…')], [lead], true);
  assert.deepEqual(marks.get(1), { turn: lead, label: true, drewOn: null });
});

test('records pair with prompts in order, so a repeated prompt without the Identity stays plain', () => {
  const entries = [user('Add a dark mode toggle'), said('One.'), user('Add a dark mode toggle'), said('Two.')];
  const marks = identityMarks(entries, [lead], false);
  assert.equal(marks.get(1).label, true);
  assert.equal(marks.has(3), false);
});

test('a known speaker overrides legacy marks without consuming a later matching record', () => {
  const entries = [
    { ...user(lead.prompt), identityName: 'Dial' }, said('Default.'),
    { ...user(lead.prompt), identityName: lead.name }, said('Custom.'),
  ];
  const marks = identityMarks(entries, [lead], false);
  assert.equal(marks.has(1), false);
  assert.equal(marks.get(3)?.turn.name, lead.name);
});
