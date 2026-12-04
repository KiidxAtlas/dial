import { test } from 'node:test';
import assert from 'node:assert/strict';
import { workspacePreference } from './workspacePrefs.ts';

for (const optedIn of [false, true]) {
  test(`workspace migration preserves widths with opt-in ${optedIn}`, (t) => {
    const prefs = { narrowWidth: 360, wideWidth: 700, autoOpenPreviews: true };
    if (optedIn) prefs.previewAutoOpenOptIn = true;
    const values = new Map([['dial.workspace', JSON.stringify(prefs)], ['dial.files.recent', '{}']]);
    const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
    Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
      getItem: key => values.get(key) ?? null,
      setItem: (key, value) => values.set(key, value),
      removeItem: key => values.delete(key),
    } });
    t.after(() => original ? Object.defineProperty(globalThis, 'localStorage', original) : delete globalThis.localStorage);
    const expected = { narrowWidth: 360, wideWidth: 700, sidebarWidth: null, previewAutoOpenOptIn: optedIn };
    assert.deepEqual(workspacePreference.read(), expected);
    assert.deepEqual([...values], [['dial.files.recent', '{}'], ['dial.workspace.v1', JSON.stringify(expected)]]);
    const updated = { ...expected, sidebarWidth: 340, previewAutoOpenOptIn: !optedIn };
    workspacePreference.write(updated);
    assert.deepEqual(workspacePreference.read(), updated);
  });
}
