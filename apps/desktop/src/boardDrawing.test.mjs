import test from 'node:test';
import assert from 'node:assert/strict';
import { PROFILES, linkable, linkWires, profile } from './boardProfiles.ts';
import { LINK_MARGIN, linkLayout, pinTags, placePins, roundedPath, rowY } from './boardDrawing.ts';

const at = (id, pin) => { const s = placePins(profile(id)).spots.find(s => s.pin.id === pin); return [s.side, s.row]; };

test('every pin of every board is drawn once, in its own place', () => {
  for (const board of PROFILES) {
    const { spots, rows } = placePins(board);
    assert.deepEqual(spots.map(s => s.pin.id).sort(), board.pins.map(p => p.id).sort(), board.id);
    assert.equal(new Set(spots.map(s => `${s.side}${s.row}`)).size, spots.length, board.id);
    assert.ok(spots.every(s => s.row < rows), board.id);
  }
});

test('Tiny 2040 and ESP32-CAM headers match their published pinouts', () => {
  const side = (id, side) => placePins(profile(id)).spots.filter(s => s.side === side).sort((a, b) => a.row - b.row).map(s => s.pin.label);
  assert.deepEqual(side('tiny2040', 'left'), ['VBUS', 'GND', '3V3', 'GP29', 'GP28', 'GP27', 'GP26', 'GND']);
  assert.deepEqual(side('tiny2040', 'right'), ['GP0', 'GP1', 'GP2', 'GP3', 'GP4', 'GP5', 'GP6', 'GP7']);
  assert.deepEqual(side('esp32cam', 'left'), ['5V', 'GND', 'IO12', 'IO13', 'IO15', 'IO14', 'IO2', 'IO4']);
  assert.deepEqual(side('esp32cam', 'right'), ['3V3', 'IO16', 'IO0', 'GND', 'VCC', 'U0R', 'U0T', 'GND']);
  assert.deepEqual(at('pico', 'GP0'), ['left', 0]);
});

test('linked boards cross their serial wires and never feed 5 V into a 3.3 V pin', () => {
  assert.deepEqual(linkWires(profile('tiny2040'), profile('esp32cam')).map(w => [w.from, w.to]),
    [['VBUS', '5V'], ['GND2', 'GND2'], ['GP0', 'GPIO3'], ['GP1', 'GPIO1']]);
  for (const host of PROFILES) for (const guest of linkable(host)) {
    const wires = linkWires(host, guest);
    assert.ok(wires.length >= 3, `${host.id} to ${guest.id}`);
    for (const w of wires) {
      const [from, to] = [host.pins.find(p => p.id === w.from), guest.pins.find(p => p.id === w.to)];
      assert.ok(from && to, `${host.id} ${w.from} to ${guest.id} ${w.to}`);
      if (w.kind === 'ground') assert.deepEqual([from.kind, to.kind], ['ground', 'ground']);
      if (w.kind === 'power') assert.ok(!/3\.?V?3/.test(from.label + to.label), `${host.id} to ${guest.id} power`);
    }
  }
  assert.deepEqual(linkWires(profile('esp32cam'), profile('esp32')), [], 'a board without USB cannot be the link');
  assert.equal(linkWires(profile('bridge'), profile('esp32cam')).some(w => w.kind === 'power'), false, 'an adapter’s VCC may be either voltage');
});

test('wires between boards start and end on their pins and stay in the drawing', () => {
  for (const width of [260, 400, 520]) for (const host of PROFILES) for (const guest of linkable(host)) {
    const wires = linkWires(host, guest), l = linkLayout(host, guest, wires, width), name = `${host.id} to ${guest.id} at ${width}`;
    assert.equal(l.routes.length, wires.length, name);
    assert.ok(l.host.x + l.host.width < l.guest.x, name);
    for (const { wire, points } of l.routes) {
      const row = (body, id) => rowY(body, body.place.spots.find(s => s.pin.id === id).row);
      assert.equal(points[0][1], row(l.host, wire.from), name);
      assert.equal(points.at(-1)[1], row(l.guest, wire.to), name);
      assert.ok(points.every(([x, y]) => x >= 0 && x <= width && y >= 0 && y <= l.height), name);
      assert.doesNotMatch(roundedPath(points), /NaN|undefined/, name);
    }
  }
  assert.ok(LINK_MARGIN > 0);
});

test('boards drawn from a header keep its order, gaps and repeated pins', () => {
  assert.deepEqual(at('esp32-devkitc', 'GPIO36'), ['left', 2]);
  assert.deepEqual(at('esp32-devkitc', '5V'), ['left', 18]);
  assert.deepEqual(at('nodemcu', 'GPIO5'), ['right', 1]);
  assert.deepEqual(at('d1mini', '5V'), ['right', 7]);
  assert.deepEqual(at('uno', 'A0'), ['left', 12]);
  assert.deepEqual(at('uno', 'D0'), ['right', 17]);
  assert.deepEqual(at('bluepill', 'GND_2'), ['right', 0]);
  for (const b of PROFILES.filter(p => p.columns)) assert.ok(b.usbTop !== b.usbBottom, `${b.id} shows which way up it is`);
});

test('pin functions are cut between names, never inside one', () => {
  const pin = profile('tiny2040').pins.find(p => p.id === 'GP26');
  assert.equal(pinTags(pin, 40), 'ADC0 · I²C1 SDA');
  assert.equal(pinTags(pin, 8), 'ADC0');
  assert.equal(pinTags(pin, 2), '');
});
