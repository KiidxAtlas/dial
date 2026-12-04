import test from 'node:test';
import assert from 'node:assert/strict';
import { devicePreference } from './devicePreference.ts';

function storage(t, values, failWrite = false) {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: key => values.get(key) ?? null,
    setItem: (key, value) => { if (failWrite) throw new Error('quota'); values.set(key, value); },
    removeItem: key => values.delete(key),
  } });
  t.after(() => original ? Object.defineProperty(globalThis, 'localStorage', original) : delete globalThis.localStorage);
}

const pref = devicePreference('dial.fixture', raw => JSON.parse(raw ?? '0'));

test('migrates once, writes only the current key, and leaves other domains alone', t => {
  const values = new Map([['dial.fixture', '1'], ['dial.other', '9']]);
  storage(t, values);
  assert.equal(pref.read(), 1);
  assert.deepEqual([...values], [['dial.other', '9'], [pref.key, '1']]);
  values.set('dial.fixture', '2'); // An old version wrote its key again.
  assert.equal(pref.read(), 1);
  pref.write(3);
  assert.equal(pref.read(), 3);
  assert.deepEqual([...values], [['dial.other', '9'], [pref.key, '3']]);
});

test('failed replacement leaves the only saved copy readable', t => {
  const values = new Map([['dial.fixture', '1']]);
  storage(t, values, true);
  assert.equal(pref.read(), 1);
  pref.write(3);
  assert.deepEqual([...values], [['dial.fixture', '1']]);
});

test('a malformed current value falls back without restoring an obsolete legacy value', t => {
  const values = new Map([['dial.fixture', '1'], [pref.key, '{not json']]);
  storage(t, values);
  assert.equal(pref.read(), 0);
  assert.equal(values.get(pref.key), '{not json');
  assert.equal(values.get('dial.fixture'), '1');
});
