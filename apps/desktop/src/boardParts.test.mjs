import test from 'node:test';
import assert from 'node:assert/strict';
import { PROFILES, profile } from './boardProfiles.ts';
import { PARTS, partGroups, partProfile, partWires, wirePart } from './boardParts.ts';
import { linkLayout } from './boardDrawing.ts';

const part = id => PARTS.find(p => p.id === id);
const pinsOf = (board, id) => Object.fromEntries(wirePart(profile(board), part(id)).wires.map(w => [w.part, w.pin]));
const via = (board, id) => Object.fromEntries(wirePart(profile(board), part(id)).wires.map(w => [w.part, w.via]));

test('every part on every board uses real, usable pins, and no signal pin twice', () => {
  assert.equal(new Set(PARTS.map(p => p.id)).size, PARTS.length);
  for (const board of PROFILES) for (const p of PARTS) {
    const wiring = wirePart(board, p);
    if (!wiring) continue;
    const at = `${board.id}/${p.id}`, signals = [];
    wiring.wires.forEach((w, i) => {
      const pin = board.pins.find(x => x.id === w.pin), role = p.leads[i][1];
      assert.ok(pin, `${at} uses ${w.pin}`);
      assert.notEqual(pin.kind, 'reserved', `${at} uses ${w.pin}`);
      if (role === 'gnd') assert.equal(pin.kind, 'ground', at);
      else if (['v', '3v', '5v'].includes(role)) assert.equal(pin.kind, 'power', at);
      else { assert.ok(['io', 'caution'].includes(pin.kind), `${at} ${w.pin}`); signals.push(pin.id); }
      if (['out', 'io', 'tx', 'sck', 'mosi', 'cs', 'sda', 'scl'].includes(role)) assert.ok(!pin.functions.includes('Input only'), `${at} drives ${w.pin}`);
      if (role === 'analog') assert.ok(pin.functions.some(f => f.startsWith('Analog in')), `${at} reads ${w.pin}`);
    });
    assert.equal(new Set(signals).size, signals.length, at);
  }
});

test('buses use the pins the board puts them on', () => {
  assert.deepEqual(pinsOf('nodemcu', 'ssd1306'), { GND: 'GND', VCC: '3V3', SCL: 'GPIO5', SDA: 'GPIO4' });
  assert.deepEqual(pinsOf('esp32-devkit-v1', 'ssd1306'), { GND: 'GND', VCC: '3V3', SCL: 'GPIO22', SDA: 'GPIO21' });
  assert.deepEqual(pinsOf('uno', 'bme280'), { GND: 'GND', VCC: '3V3', SCL: 'A5', SDA: 'A4' });
  assert.equal(pinsOf('tiny2040', 'gps').RX, 'GP0', 'the board sends to the part\'s receive pin');
  const sd = pinsOf('uno', 'microsd');
  assert.deepEqual([sd.CLK, sd.MOSI, sd.MISO, sd.CS], ['D13', 'D11', 'D12', 'D10']);
});

test('signals above a pin\'s limit are stepped down', () => {
  assert.match(via('esp32-devkitc', 'hcsr04').ECHO, /divider/);
  assert.equal(via('esp32-devkitc', 'hcsr04').TRIG, undefined);
  assert.equal(via('uno', 'hcsr04').ECHO, undefined);
  assert.equal(via('pico', 'lcd1602').SDA, 'level shifter');
  assert.equal(via('uno', 'ssd1306').SDA, 'level shifter');
  assert.equal(via('uno', 'microsd').MISO, undefined, '3.3 V into a 5 V board is safe');
  assert.equal(via('uno', 'microsd').MOSI, 'level shifter');
  assert.equal(via('pico', 'ssd1306').SDA, undefined);
});

test('a board without the pins a part needs does not offer it', () => {
  const offers = (board, id) => partGroups(profile(board)).some(([, list]) => list.some(p => p.id === id));
  assert.equal(offers('lolin32-lite', 'servo'), false, 'it has no 5 V pin');
  assert.equal(offers('nodemcu', 'joystick'), false, 'it has one analog input');
  assert.equal(offers('uno', 'max98357'), false, 'it has no I2S');
  assert.deepEqual(partGroups(profile('bridge')), []);
});

test('parts are drawn in full beside a drawn board, on narrow and wide panels', () => {
  for (const width of [260, 340, 520]) for (const board of PROFILES.filter(p => p.layout !== 'list')) for (const p of PARTS) {
    const wiring = wirePart(board, p);
    if (!wiring) continue;
    const at = `${board.id}/${p.id}@${width}`, l = linkLayout(board, partProfile(p, board), partWires(p, wiring), width);
    assert.equal(l.routes.length, p.leads.length, at);
    assert.ok(l.host.width > 40 && l.guest.width > 40, `${at} ${l.host.width} ${l.guest.width}`);
    assert.ok(l.guest.x >= l.host.x + l.host.width, `${at} overlaps`);
    for (const { points } of l.routes) for (const [x, y] of points) assert.ok(x >= 0 && x <= width && y >= 0 && y <= l.height, `${at} leaves the drawing at ${x},${y}`);
  }
});
