// Writes src/boardPins.json: the pin facts of src/boardProfiles.ts in the form the agent's board
// tools (src-tauri/src/boards/wiring.rs) read. Run after changing a profile:
//   node scripts/board-pins.mjs
import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { PROFILES } from '../src/boardProfiles.ts';

export function boardPins() {
  const boards = PROFILES.map(p => ({
    id: p.id, name: p.name, logic: p.logic, baud: p.baud, note: p.pinNote,
    // False when the profile leaves out usable pins.
    complete: !p.partial,
    pins: p.pins.map(({ id, label, kind, functions, note }) => ({ id, label, kind, functions, note })),
  }));
  return JSON.stringify(boards, null, 1) + '\n';
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  writeFileSync(new URL('../src/boardPins.json', import.meta.url), boardPins());
}
