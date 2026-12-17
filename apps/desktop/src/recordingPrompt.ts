import { mediaKind } from './attachmentFormats.ts';

const header = 'Attached files (read these workspace copies as needed):';
// Recognize Desktop's staged suffix, including legacy journals. These are display
// hints, not delivery receipts; loading still goes through the project file guard.
const stagedFile = /^- `((\.dial-attachments-[a-zA-Z0-9]{6})\/([1-9]\d*)-([\p{L}\p{N}_.-]+))`$/u;

export function recordingPrompt(text: string) {
  const start = text.lastIndexOf(`\n\n${header}\n`);
  const caption = start < 0 ? '' : text.slice(0, start);
  const block = start < 0 ? text : text.slice(start + 2);
  if (!block.startsWith(`${header}\n`)) return;
  const files: { path: string; name: string; notes: string[] }[] = [];
  let folder: string | undefined;
  for (const line of block.slice(header.length + 1).split('\n')) {
    const match = stagedFile.exec(line);
    if (match) {
      if ((folder && folder !== match[2]) || Number(match[3]) !== files.length + 1) return;
      folder = match[2];
      files.push({ path: match[1], name: match[4], notes: [] });
    } else if (line.startsWith('  - ') && files.length) {
      files.at(-1)!.notes.push(line.slice(4));
    } else return;
  }
  const videos = files.filter(file => mediaKind(file.name) === 'video').map(file => {
    const native = file.notes.some(note => note.startsWith('Sent to the model as video input: '));
    const sheets = file.notes.some(note => /^Sheet \d+, frames #/.test(note));
    const transcript = file.notes.some(note => note.startsWith('speech transcript with timestamps:'));
    // Older original-native sends had no note, just like unprepared file references.
    const mode = native ? 'native video' : sheets ? 'sampled frames'
      : file.notes.length ? 'file reference' : 'file reference (preparation not recorded)';
    const input = `${mode}${transcript ? ' + speech transcript reference' : ''}`;
    return { ...file, input };
  });
  return { caption, videos, otherFiles: files.filter(file => mediaKind(file.name) !== 'video'), block };
}

/** The staging step sanitizes the replay name from replay.ts. Keep arbitrary filenames verbatim. */
export function attachmentChip(file: { name: string; notes: string[] }) {
  const audio = mediaKind(file.name) === 'audio';
  const replay = /^Screen_replay_sound__last_(\d+)s_\.wav$/.exec(file.name);
  const label = replay ? `Screen replay sound · ${replay[1]}s` : file.name;
  const status = file.notes.some(note => note.startsWith('speech transcript with timestamps:')) ? 'Transcript'
    : file.notes.some(note => note.startsWith('no transcript:')) ? 'No transcript'
    : file.notes.includes('no speech found to transcribe') ? 'No speech' : '';
  return { label, audio, status };
}
