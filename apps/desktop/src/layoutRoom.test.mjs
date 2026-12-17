import test from 'node:test';
import assert from 'node:assert/strict';
import { clampSidebarWidth, defaultSidebarWidth, maxInspectorWidth, maxSidebarWidth, MIN_WIDTH, sidebarFits } from './layoutRoom.ts';

test('the sidebar steps aside only while an open inspector leaves the conversation too little room', () => {
  assert.equal(sidebarFits(900, false), true);
  assert.equal(sidebarFits(1000, true), false);
  assert.equal(sidebarFits(1027, true), false);
  assert.equal(sidebarFits(1028, true), true);
  assert.equal(sidebarFits(1600, true), true);
});

test('a wide panel gets its room: the sidebar steps aside for it sooner than for a list', () => {
  assert.equal(sidebarFits(1150, true, false), true);
  assert.equal(sidebarFits(1150, true, true), false);
  assert.equal(sidebarFits(1187, true, true), false);
  assert.equal(sidebarFits(1188, true, true), true);
  assert.equal(sidebarFits(900, false, true), true);
});

test('the inspector keeps the conversation its room and never drops below its minimum', () => {
  assert.equal(maxInspectorWidth(1000), 460);
  assert.equal(maxInspectorWidth(1400, 260), 580);
  assert.equal(maxInspectorWidth(1400, 380), 460);
  assert.equal(maxInspectorWidth(600, 260), MIN_WIDTH);
  assert.equal(maxInspectorWidth(1400, null), 632);
});

test('an automatic sidebar gives the panel room and restores its width on close', () => {
  for (const [windowWidth, panelWidth, expected] of [
    [1080, 300, 220], [1280, 620, 208], [1400, 620, 220], [1440, 620, 260],
  ]) {
    assert.equal(defaultSidebarWidth(windowWidth, panelWidth), expected);
    assert.equal(defaultSidebarWidth(windowWidth), 260);
  }
});

test('sidebar resizing respects the room available in each layout', () => {
  assert.equal(defaultSidebarWidth(799), 208);
  assert.equal(defaultSidebarWidth(800), 260);
  assert.equal(maxSidebarWidth(1400, false, false), 480);
  assert.equal(maxSidebarWidth(1080, true, false), 260);
  assert.equal(maxSidebarWidth(1240, true, true), 260);
  assert.equal(clampSidebarWidth(25, maxSidebarWidth(600, false, false)), 180);
  assert.equal(clampSidebarWidth(360, maxSidebarWidth(600, false, false)), 280);
});
