import assert from 'node:assert/strict';
import test from 'node:test';
import { createServer } from 'vite';

test('video and audio attachments ask only for the tools that are missing', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { mediaKind, missingMediaTools } = await vite.ssrLoadModule('/src/mediaTools.ts');
  assert.equal(mediaKind('Kapture.MP4'), 'video');
  assert.equal(mediaKind('memo.m4a'), 'audio');
  assert.equal(mediaKind('notes.md'), null);
  const report = (installed) => ({ capabilities: ['ffmpeg', 'whisper-cpp'].map(id => ({ id, name: id, installed: installed.includes(id), path: null })) });
  const ids = (names, r) => missingMediaTools(names, r).map(tool => tool.id);
  assert.deepEqual(ids(['clip.mov'], report([])), ['ffmpeg', 'whisper-cpp']);
  assert.deepEqual(ids(['clip.mov', 'notes.md'], report(['ffmpeg'])), ['whisper-cpp']);
  assert.deepEqual(ids(['memo.wav'], report(['ffmpeg', 'whisper-cpp'])), []);
  assert.deepEqual(ids(['notes.md'], report([])), [], 'other files need nothing');
  assert.deepEqual(ids(['clip.mov'], null), [], 'an unknown report shows nothing');
  assert.deepEqual(ids(['clip.mov'], { capabilities: [] }), [], 'an engine without the recipe shows nothing');
});

test('chat setup follows current failures, not instructions in successful output or past turns', async t => {
  const vite = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true }, server: { middlewareMode: true, ws: false } });
  t.after(() => vite.close());
  const { setupHints } = await vite.ssrLoadModule('/src/capabilitySetup.ts');
  const failed = { kind: 'tool', state: 'failed', output: { text: 'video reads need ffmpeg and ffprobe; set them up with /setup ffmpeg' } };
  assert.deepEqual(setupHints([failed]), ['ffmpeg']);
  assert.deepEqual(setupHints([{ ...failed, state: 'succeeded' }]), []);
  assert.deepEqual(setupHints([failed, { kind: 'user', text: '/setup foo' }, { kind: 'assistant', text: '/setup foo' }]), []);
  assert.deepEqual(setupHints([{ kind: 'error', message: 'try dial setup node' }]), ['node']);
  assert.deepEqual(setupHints([{ kind: 'error', message: 'sh: ffprobe: command not found' }]), ['ffmpeg']);
  assert.deepEqual(setupHints([{ kind: 'error', message: 'file /setup/path not found' }]), []);
});
