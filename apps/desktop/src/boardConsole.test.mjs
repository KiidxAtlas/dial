import test from 'node:test';
import assert from 'node:assert/strict';
import { profile } from './boardProfiles.ts';
import { linkPrompt, boardDetails, boardKey, boardName, cleanLog, findBoard, firmwareLog, hexRows, lineStamper, parseHex, serialHealth, serialSettings } from './boardConsole.ts';

const board = (over) => ({ path: '/dev/cu.x', transport: 'usb', product: null, manufacturer: null, serial_number: null, usb_id: null, kind: null, hint: null, ...over });

test('Espressif built-in USB is named as a board, and its real USB maker stays in the details', () => {
  const b = board({ product: 'USB JTAG/serial debug unit', manufacturer: 'Espressif', kind: 'Espressif ESP32 (native USB)' });
  assert.equal(boardName(b), 'ESP32 board');
  assert.match(boardDetails(b), /Espressif/);
});

test('programming a linked board asks first and spells out each wire and the jumper', () => {
  const text = linkPrompt(profile('tiny2040'), profile('esp32cam'), '/dev/cu.x');
  for (const part of ['through my Pimoroni Tiny 2040 on /dev/cu.x', '- VBUS → 5V', '- GND → GND', '- GP0 → GPIO3 (U0R)', '- GP1 → GPIO1 (U0T)', 'GPIO0 (IO0) joined to GND while it resets', 'ask me before you replace the program']) assert.ok(text.includes(part), part);
  assert.doesNotMatch(linkPrompt(profile('bridge'), profile('esp32cam'), ''), /5 V power/);
});

test('a returning board follows its serial, not an unrelated device reusing the port', () => {
  const original = board({ usb_id: '1234:5678', serial_number: 'A' });
  const moved = { ...original, path: 'COM4' };
  assert.equal(boardKey(original), boardKey(moved));
  for (const change of [{ serial_number: 'B' }, { usb_id: '4321:8765' }, { serial_number: null }]) {
    const other = { ...original, ...change };
    assert.notEqual(boardKey(original), boardKey(other));
    assert.equal(findBoard([other], original, true), undefined);
    assert.equal(findBoard([other, moved], original, true), moved);
  }
  assert.equal(findBoard([original, moved], original), original);
  assert.equal(findBoard([original, moved], original, true), undefined);
  const anonymous = board({ product: 'UART' });
  assert.equal(findBoard([{ ...anonymous, path: 'COM5' }, board({ product: 'Other' })], anonymous, true), undefined);
  assert.equal(findBoard([anonymous], anonymous, true), anonymous);
});

test('custom serial settings override defaults; reset or invalid storage uses a fresh profile', () => {
  const profile = { baud: 9600, ending: 'crlf' };
  const custom = { baud: 57600, ending: 'none', framing: { dataBits: 7, parity: 'even', stopBits: 2, flow: 'software' } };
  assert.deepEqual(serialSettings(JSON.stringify(custom), profile), custom);
  const defaults = { ...profile, framing: { dataBits: 8, parity: 'none', stopBits: 1, flow: 'none' } };
  for (const saved of [null, '{', 'null', ...[{ baud: -1 }, { ending: 'constructor' }, { framing: { ...custom.framing, parity: 'bad' } }].map(change => JSON.stringify({ ...custom, ...change }))]) {
    assert.deepEqual(serialSettings(saved, profile), defaults);
  }
  assert.deepEqual(serialSettings(null), { ...defaults, baud: 115200, ending: 'lf' });
});

test('names a device by its own name, then the guess, then how it is attached', () => {
  const flipper = board({ product: 'Flipper Ana7one', kind: 'Flipper Zero', manufacturer: 'Flipper Devices Inc.', usb_id: '0483:5740', serial_number: 'flip_Ana7one' });
  assert.equal(boardName(flipper), 'Flipper Ana7one');
  assert.equal(boardDetails(flipper), 'Flipper Zero · Flipper Devices Inc. · USB 0483:5740 · S/N flip_Ana7one');
  const bridge = board({ kind: 'FTDI USB-serial bridge', usb_id: '0403:6001' });
  assert.equal(boardName(bridge), 'FTDI USB-serial bridge');
  assert.equal(boardDetails(bridge), 'USB 0403:6001');
  assert.equal(boardName(board({ transport: 'bluetooth' })), 'Bluetooth serial port');
  assert.equal(boardDetails(board({ transport: 'bluetooth' })), '');
  assert.equal(boardDetails(board({ transport: 'other', product: ' ' })), '');
});

test('reads hex bytes in the usual spellings and refuses anything else', () => {
  for (const text of ['DE AD be ef', '0xDE,0xAD,0xBE,0xEF', 'deadbeef', 'de:ad-be;ef']) {
    assert.deepEqual([...parseHex(text)], [0xde, 0xad, 0xbe, 0xef], text);
  }
  assert.deepEqual([...parseHex('1 2 a')], [1, 2, 10]);
  for (const text of ['', '  ', 'hello', 'abc', '0x', 'de ag']) assert.equal(parseHex(text), null, text);
});

test('hex rows show sixteen bytes with their printable text', () => {
  const bytes = Uint8Array.from([...'Hello, board!\r\n'].map(c => c.charCodeAt(0)).concat([0, 0xff]));
  assert.equal(hexRows(bytes),
    '48 65 6c 6c 6f 2c 20 62 6f 61 72 64 21 0d 0a 00  Hello, board!...\r\n' +
    'ff                                               .\r\n');
  assert.equal(hexRows(new Uint8Array()), '');
});

test('log text drops colour codes and control characters but keeps lines and tabs', () => {
  assert.equal(cleanLog('\x1b[0;32mI (31) boot: ok\x1b[0m\r\n>>> \x07a\tb\rc\x1b]0;title\x07'), 'I (31) boot: ok\n>>> a\tb\nc');
});

test('serial health explains silence, wrong speed, flashing mode and power loss, but not normal output', () => {
  const kind = (over) => serialHealth({ heard: true, seconds: 60, raw: '', hex: false, ...over })?.kind;
  assert.equal(kind({ heard: false, seconds: 4 }), undefined);
  assert.equal(kind({ heard: false, seconds: 5 }), 'silent');
  const garbage = '\ufffd\x00x\ufffd~\x1e'.repeat(10);
  assert.equal(kind({ raw: garbage }), 'garbled');
  assert.equal(kind({ raw: garbage, hex: true }), undefined);
  assert.equal(kind({ raw: '\ufffd\x00' }), undefined, 'a little line noise is not a wrong speed');
  assert.equal(kind({ raw: garbage.repeat(3) + 'temp=21.4 hum=40\r\n'.repeat(30) }), undefined, 'recovered output');
  assert.equal(kind({ raw: '\x1b[0;32mI (31) boot: ok\x1b[0m\r\n'.repeat(5) + 'température 21°\r\n' }), undefined);
  assert.equal(kind({ raw: 'rst:0x1 (POWERON_RESET)\r\nwaiting for download\r\n' }), 'flashing');
  assert.equal(kind({ raw: 'waiting for download\r\nhello, uptime 12 ms\r\n' }), undefined);
  assert.equal(kind({ raw: 'Brownout detector was triggered\r\n' }), 'brownout');
});

test('timestamps mark each line once, even when a line arrives in pieces', () => {
  const stamp = lineStamper(), at = new Date(2026, 0, 2, 3, 4, 5, 6);
  const show = text => new TextDecoder().decode(stamp(new TextEncoder().encode(text), at)).replaceAll('\x1b[2m03:04:05.006\x1b[22m ', '@');
  assert.equal(show('a'), '@a');
  assert.equal(show('é\r\nb\n\n'), 'é\r\n@b\n\n');
  assert.equal(show('c'), '@c');
});

test('firmware output batches bursts, flushes the final partial batch and discards reset jobs', t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const stream = firmwareLog(), job = { log: 'start ' };
  for (const chunk of ['\x1b[', '32m🚀', '\r', '\n']) stream.append(job, chunk);
  t.mock.timers.tick(99);
  assert.equal(job.log, 'start ');
  t.mock.timers.tick(1);
  assert.equal(cleanLog(job.log), 'start 🚀\n');
  stream.append(job, '終');
  stream.flush();
  assert.equal(job.log, 'start \x1b[32m🚀\r\n終');
  stream.append(job, 'discard');
  stream.reset();
  t.mock.timers.tick(100);
  assert.ok(job.log.endsWith('終'));
  stream.append(job, '🚀' + 'a'.repeat(199_999));
  stream.flush();
  assert.ok(job.log === 'a'.repeat(199_999));
});
