import assert from 'node:assert/strict';
import test from 'node:test';
import { recordingPrompt } from './recordingPrompt.ts';

const header = 'Attached files (read these workspace copies as needed):';
const folder = '.dial-attachments-Ab12Cd';
const path = `${folder}/1-démo.mp4`;
const row = (file, ...notes) => [`- \`${file}\``, ...notes.map(note => `  - ${note}`)].join('\n');
const staged = (...rows) => [header, ...rows].join('\n');

test('staged recordings separate the caption, all clips, and other files', () => {
  const caption = `Compare these\n\n${header}\n- \`literal.mp4\``;
  const block = staged(
    row(path, 'Sent to the model as video input: original recording.'),
    row(`${folder}/2-notes.txt`),
    row(`${folder}/3-old.mkv`, `Sent to the model as video input: \`${folder}/3-old.mkv.model.mp4\`, a 320×180, 10 fps copy.`),
  );
  const result = recordingPrompt(`${caption}\n\n${block}`);
  assert.equal(result.caption, caption);
  assert.equal(result.block, block);
  assert.deepEqual(result.videos.map(({name, input}) => [name, input]), [['démo.mp4', 'native video'], ['old.mkv', 'native video']]);
  assert.deepEqual(result.otherFiles, [{ path: `${folder}/2-notes.txt`, name: 'notes.txt', notes: [] }]);
});

test('preparation hints distinguish sampled frames, speech references, and unknown history', () => {
  const sheet = `Sheet 1, frames #1–#12 (0:00–0:10): \`${path}.sheet-1.jpg\``;
  const speech = `speech transcript with timestamps: \`${path}.transcript.txt\``;
  const fallback = 'Not sent as video input (14 MiB at most, and a smaller copy could not be made: invalid data); frames and a transcript follow instead.';
  for (const [notes, label] of [
    [[fallback, sheet, speech], 'sampled frames + speech transcript reference'],
    [[sheet, 'no speech found to transcribe'], 'sampled frames'],
    [[speech], 'file reference + speech transcript reference'],
    [[fallback, 'no frames: invalid data'], 'file reference'],
    [[], 'file reference (preparation not recorded)'],
  ]) {
    const result = recordingPrompt(staged(row(path, ...notes)));
    assert.equal(result.caption, '');
    assert.equal(result.videos[0].input, label);
    assert.deepEqual(result.videos[0].notes, notes);
  }
});

test('ordinary paths and lookalike text outside a valid staged suffix remain text', () => {
  for (const text of [
    'Watch clip.mp4', staged(row('clip.mp4')), staged(row('../clip.mp4')),
    staged(row('.dial-attachments-example/1-demo.mp4')), staged(row(`${folder}/2-demo.mp4`)),
    staged(row(path), row('.dial-attachments-Zz99Qq/2-demo.mp4')),
    `${staged(row(path))}\nWhat do you see?`, staged(row(`${folder}/1-notes.txt`)),
  ]) assert.equal(recordingPrompt(text), undefined, text);
});
