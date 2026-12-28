import test from "node:test";
import assert from "node:assert/strict";
import { findOccurrences, transcriptCandidates } from "./chatFind.ts";
import { relatedRequests, requestOutline, scrollKey } from "./chatScroll.ts";
import { entryKey, parseLayout } from "./ui.ts";

const tool = (over) => ({ kind: "tool", key: "t", label: "bash", target: "npm test", input: null, output: null, ...over });

test("find matches reasoning and tool input and output, not only labels", () => {
  const entries = [
    { kind: "user", text: "Fix the parser", images: 0 },
    { kind: "assistant", text: "Done.", reasoning: "The tokenizer drops quotes", streaming: false, abandoned: false },
    tool({ output: { caption: "output", text: "3 tests FAILED" } }),
    tool({ input: { caption: "input", text: "grep -rn Tokenizer" } }),
    { kind: "error", message: "Rate limited" },
  ];
  const rows = (q) => findOccurrences(entries, q).map(hit => [hit.entry, hit.field]);
  assert.deepEqual(rows('tokenizer'), [[1, 'reasoning'], [3, 'input']]);
  assert.deepEqual(rows('failed'), [[2, 'output']]);
  assert.deepEqual(rows('npm test'), [[2, 'target'], [3, 'target']]);
  assert.deepEqual(rows('  '), []);
  assert.deepEqual(rows('bash npm'), [], 'a match cannot straddle unrelated fields');
  const repeated = [{ kind: 'user', text: 'İ [x] then [X]' }];
  assert.deepEqual(findOccurrences(repeated, '[x]').map(m => [m.start, m.end]), [[2, 5], [11, 14]]);
  assert.deepEqual(transcriptCandidates([...entries, entries[0]], { role: 'user', preview: entries[0].text }), [0, 5]);
});

test('find reveals received text and sender; only journaled mail can be a saved user-role hit', () => {
  const text = '[Message from scout]\n<em>needle</em>\nlast line';
  const rows = ['journal', 'workerNotice'].map(source => ({ kind: 'received', source, sender: 'scout', text }));
  assert.deepEqual(findOccurrences(rows, 'needle').map(m => [m.entry, m.field, text.slice(m.start, m.end)]), [[0, 'text', 'needle'], [1, 'text', 'needle']]);
  assert.deepEqual(findOccurrences(rows, 'scout').map(m => m.field), ['sender', 'text', 'sender', 'text']);
  assert.deepEqual(transcriptCandidates(rows, { role: 'user', preview: text }), [0]);
});

test("transcript keys distinguish sessions and workspaces", () => {
  assert.notEqual(scrollKey("/p", "a"), scrollKey("/p", "b"));
  assert.notEqual(scrollKey("/p", "a"), scrollKey("/q", "a"));
  assert.equal(scrollKey("/p", null), null);
});

test('bookmarks follow requests across tool changes, distinguishing repeats and edits', () => {
  const request = { kind: 'user', text: 'same\n request', images: 0 };
  const [first, second] = requestOutline([request, tool(), request]);
  assert.equal(second.title, 'same request');
  assert.equal(second.index, 2);
  assert.notEqual(first.id, second.id);
  assert.equal(second.id, requestOutline([request, request])[1].id);
  assert.notEqual(second.id, requestOutline([request, { ...request, text: 'edited' }])[1].id);
});

test('related topics favor shared specifics over boilerplate and ignore pasted context', () => {
  const outline = requestOutline([
    '## Parser diagnostics\nMore context', 'Parser fixtures', 'Parser docs', 'Parser errors',
    'Please check this\n\nParser diagnostics', 'Please check that', 'Other', 'Unrelated',
    'Please check PARSER diagnostics',
  ].map(text => ({ kind: 'user', text, images: 0 })));
  assert.equal(outline[0].title, 'Parser diagnostics');
  assert.deepEqual(relatedRequests(outline, 8).map(r => r.number), [0, 3, 2]);
  assert.deepEqual(relatedRequests(outline, 4), []);
  assert.deepEqual(relatedRequests(outline.slice(0, 4), 2), []);
});

test("expanded keys differ between sessions", () => {
  assert.notEqual(entryKey("a", "prompt", 3), entryKey("b", "prompt", 3));
  assert.notEqual(entryKey("a", "prompt", 3), entryKey("a", "reasoning", 3));
});

test("a stored layout falls back to the defaults for missing or bad values", () => {
  const defaults = { sidebarOpen: true, inspectorOpen: false, inspectorTab: "plan", dockedPanel: null };
  assert.deepEqual(parseLayout(null), defaults);
  assert.deepEqual(parseLayout("not json"), defaults);
  assert.deepEqual(parseLayout('{"sidebarOpen":"no","inspectorTab":"nope"}'), defaults);
  assert.deepEqual(parseLayout('{"terminalDocked":true}'), { ...defaults, dockedPanel: 'terminal' });
  assert.deepEqual(parseLayout('{"dockedPanel":"changes"}'), defaults);
  for (const [inspectorTab, dockedPanel] of [['terminal', 'terminal'], ['workers', 'browser'], ['peers', 'workers'], ['browser', 'files']]) {
    const layout = { sidebarOpen: false, inspectorOpen: true, inspectorTab, dockedPanel };
    assert.deepEqual(parseLayout(JSON.stringify(layout)), layout);
  }
});
