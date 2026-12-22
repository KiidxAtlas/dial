'use strict';
// Standalone transport regressions: make test-drivers
// Run with each supported Node release; no sandbox or desktop host is required.
const assert = require('node:assert/strict');
const { spawn, spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

function wireSafe(value) {
  if (typeof value === 'string') assert.equal(value, value.toWellFormed());
  else if (value && typeof value === 'object') {
    for (const [key, item] of Object.entries(value)) { wireSafe(key); wireSafe(item); }
  }
}

function run(frames, python = false, cwd = undefined) {
  const child = spawnSync(python ? (process.env.DIAL_TEST_PYTHON || 'python3') : process.execPath,
    [path.join(__dirname, python ? '../kernel/driver.py' : 'driver.cjs')], {
      cwd,
      input: frames.map(frame => JSON.stringify(frame) + '\n').join(''),
      encoding: 'utf8', timeout: 10000, maxBuffer: 16 * 1024 * 1024,
      stdio: python ? ['pipe', 'pipe', 'pipe'] : ['pipe', 'pipe', 'pipe', 'pipe'],
    });
  assert.ifError(child.error);
  assert.equal(child.status, 0, child.stderr);
  const output = (python ? child.stdout : child.output[3]).trim().split('\n').map(JSON.parse);
  output.forEach(wireSafe);
  return output;
}

const cell = (id, code) => ({ id, code });
const reply = (callback_id, operation_id, data, text = '', is_error = false) =>
  ({ callback_id, operation_id, result: { data, text, is_error } });

for (const python of [false, true]) {
  test(`portable binary helpers use explicit endian and reject truncation (${python ? 'Python' : 'Node'})`, () => {
    const install = (!python ? fs.readFileSync(path.join(__dirname, 'binary.js'), 'utf8') + '\n' : '') + fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const code = python ? "dial.hex(dial.pack('>Ih', [0x01020304, -2]))" : "dial.hex(dial.pack('>Ih', [0x01020304, -2]))";
    const invalid = python ? "dial.pack('<B', [256])" : "dial.pack('<B', [256])";
    const truncated = python ? "dial.unpack('>I', bytes([1,2]))" : "dial.unpack('>I', [1,2])";
    const frames = run([cell(0, install),cell(1,code),cell(2,invalid),cell(3,truncated)],python);
    assert.match(frames[1].result.value, /01 02 03 04 ff fe/);
    assert.ok(frames[2].result.error);
    assert.ok(frames[3].result.error);
    assert.equal(frames.filter(frame => frame.callback).length, 0);
  });

  test(`readJson tolerates one initial BOM without rereading or changing text (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const read = method => `${python ? '' : 'await '}dial.${method}('data')`;
    const content = '\uFEFF{"n":7}';
    const frames = run([cell(0, install), cell(1, read('readJson')), reply(1, 1, {content}),
      cell(2, read('readJson')), reply(2, 2, {content:'\uFEFF' + content}),
      cell(3, read('readJson')), reply(3, 3, {content:'\uFEFF{'}),
      cell(4, `(${read('readText')})[0] == '\\uFEFF'`), reply(4, 4, {content}),
      cell(5, read('readJson')), reply(5, 5, null, 'read denied', true)], python);
    assert.deepEqual(frames.filter(frame => frame.callback).map(f => f.operation_id), [1,2,3,4,5]);
    const results = frames.filter(frame => frame.result).map(frame => frame.result);
    assert.match(results[1].value, /7/);
    assert.ok(results[2].error && results[3].error);
    assert.match(results[4].value, /true/i);
    assert.match(results[5].error, /read denied/);
  });

  test(`portable JSON rejects nonfinite values before any write (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const code = python ? "dial.writeJson('bad.json', {'value':float('nan')})" : "await dial.writeJson('bad.json', {value:NaN})";
    const frames = run([cell(0, install), cell(1, code)], python);
    assert.equal(frames.filter(frame => frame.callback).length, 0);
    assert.ok(frames.find(frame => frame.id === 1).result.error);
  });

  test(`batch errors never replay possibly completed mutations (${python ? 'Python' : 'Node'})`, () => {
    const code = python ? "tool.batch([{'name':'write', 'args':{'path':'once'}}])" : "await tool.batch([{name:'write',args:{path:'once'}}])";
    const frames = run([cell(1, code), reply(1, 1, null, 'dial.batch failed after a write', true)], python);
    assert.equal(frames.filter(frame => frame.callback).length, 1);
    assert.match(frames.find(frame => frame.result).result.error, /failed after a write/);
  });

  test(`overwrites never read implicitly and forward only an explicit digest (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const digest = 'b'.repeat(64);
    const plain = python ? "dial.writeText('x', 'new')" : "await dial.writeText('x', 'new')";
    const explicit = python ? `dial.writeText('x', 'new', expected_sha256='${digest}')`
      : `await dial.writeText('x', 'new', {expectedSha256:'${digest}'})`;
    const refusal = 'x has no current source/read witness (read `x` first)';
    const frames = run([cell(0, install), cell(1, plain), reply(1, 1, null, refusal, true),
      cell(2, explicit), reply(2, 2, null)], python);
    const calls = frames.filter(frame => frame.callback);
    // The refused plain write is never followed by a read; the explicit one forwards the digest.
    assert.deepEqual(calls.map(call => call.name), ['write', 'write']);
    assert.deepEqual(calls[1].arguments, {path:'x', content:'new', expected_sha256:digest});
    const denied = frames.find(frame => frame.id === 1).result;
    assert.match(denied.error, /do not read files implicitly/);
    assert.equal(denied.tool_error.callback, 'write');
    assert.equal(denied.tool_error.text, refusal);
  });

  test(`explicit overwrite digests are validated before any write (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const bad = python ? "dial.writeText('x', 'new', expected_sha256='short')"
      : "await dial.writeText('x', 'new', {expectedSha256:'short'})";
    const frames = run([cell(0, install), cell(1, bad)], python);
    assert.equal(frames.filter(frame => frame.callback).length, 0);
    assert.ok(frames.find(frame => frame.id === 1).result.error);
  });

  test(`portable API reads bytes and gates dependent writes (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const read = python ? "list(dial.readBytes('source.bin'))" : "Array.from(await dial.readBytes('source.bin'))";
    const write = python ? "dial.writeBytes('new.bin', bytes([0, 255, 13, 10]))" : "await dial.writeBytes('new.bin', new Uint8Array([0,255,13,10]))";
    const batch = python ? "dial.batch([{'name':'read'}])\ndial.writeText('must-not-exist','bad')" : "await dial.batch([{name:'read'}]); await dial.writeText('must-not-exist','bad')";
    const frames = run([cell(0, install), cell(1, read), reply(1, 1, {content:'AP8NCg=='}),
      cell(2, write), reply(2, 2, {created:true}), cell(3, batch), reply(3, 3, [{is_error:true,text:'denied',data:null,status:'blocked'}])], python);
    const results = frames.filter(frame => frame.result);
    assert.equal(results[0].result.error, null);
    assert.match(results[1].result.value, /0, 255, 13, 10/);
    assert.match(results[3].result.error, /prerequisites failed/);
    const calls = frames.filter(frame => frame.callback);
    assert.equal(calls.length, 3, 'dependent write must never run');
    assert.deepEqual(calls[1].arguments, {path:'new.bin',content:'AP8NCg==',encoding:'base64'});
  });

  test(`portable checks send only whole-file identities (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const source = {path:'short.txt', sha256:'a'.repeat(64)};
    const receipt = {...source, encoding:'text', content:'x', bytes:1, artifact:null};
    const check = method => python ? `dial.check('saved', True, dial.${method}('short.txt'))`
      : `await dial.check('saved', true, await dial.${method}('short.txt'))`;
    const local = python ? "dial.check('local', True)" : "await dial.check('local', true)";
    const frames = run([cell(0, install), cell(1, check('read')), reply(1, 1, receipt), reply(2, 1, null),
      cell(2, check('readLines')), reply(3, 2, {...receipt, offset:1, lines:1, next_offset:null}),
      cell(3, local), reply(4, 3, null)], python);
    const checks = frames.filter(frame => frame.callback === 'check');
    assert.deepEqual(checks.map(frame => frame.source), [source, undefined]);
    assert.deepEqual(checks.map(c => c.observation.kind), ['check','check']);
    assert.match(frames.find(frame => frame.id === 2).result.error, /whole-file/);
  });

  test(`cases reuse examples, reject non-booleans and bind saved inputs (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const source = {path:'prefix.txt', sha256:'a'.repeat(64)};
    const load = python ? "src = dial.read('prefix.txt')\nyes, no = ['ab'], ['abc','x']"
      : "var src = await dial.read('prefix.txt'), yes = ['ab'], no = ['abc','x']";
    const cases = (py, js, negatives = 'no') => python
      ? `dial.cases('exact', lambda s: ${py}, yes, ${negatives}, src)`
      : `await dial.cases('exact', async s => ${js}, yes, ${negatives}, src)`;
    const frames = run([cell(0, install), cell(1, load), reply(1, 1, {...source, encoding:'text', content:'ab', bytes:2}),
      cell(2, cases('True', 'true', '[]')),
      cell(3, cases('1', '1')), reply(2, 3, null, 'check failed', true),
      cell(4, cases("s.startswith(src['content'])", 's.startsWith(src.content)')), reply(3, 4, null, 'check failed', true),
      cell(5, cases("s == src['content']", 's === src.content')), reply(4, 5, null)], python);
    const checks = frames.filter(f => f.callback === 'check');
    assert.deepEqual(checks.map(c => c.passed), [false, false, true]);
    assert.match(checks[0].name, /3 failed: yes\[0\] not bool/);
    assert.equal(checks[1].name, '1 failed: no[0]');
    assert.deepEqual(checks[2].source, source);
    assert.deepEqual(checks.map(c => c.observation), [3,1,0].map(failed => ({kind:'cases', positive:1, negative:2, failed})));
    const results = frames.filter(f => f.result).map(f => f.result);
    assert.match(results[2].error, /nonempty/);
    assert.ok(results[3].error && results[4].error);
    assert.equal(results[5].value, '3');
  });

  test(`contrast rejects plausible wrong answers and weak predicates (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const source = {path:'allocation.json', sha256:'a'.repeat(64)};
    const exact = python ? 'lambda s: _dial_json.loads(s) == [7,3]' : 's => JSON.stringify(JSON.parse(s)) === "[7,3]"';
    const weak = python ? 'lambda s: sum(_dial_json.loads(s)) == 10' : 's => JSON.parse(s).reduce((x,y)=>x+y) === 10';
    for (const [content, predicate, outcome] of [
      ['[7,3]', exact, 'rejected'], ['[7,3]', weak, 'not_rejected'], ['[3,7]', exact, 'saved_mismatch'],
      ['[3,7]', weak, 'identical'], ['[7,3]', python ? 'lambda s: 1' : 's => 1', 'saved_mismatch'],
    ]) {
      const passed = outcome === 'rejected';
      const code = `${python ? '' : 'await '}dial.contrast('allocation', 'allocation.json', ${predicate}, '[3,7]')`;
      const frames = run([cell(0, install), cell(1, code),
        reply(1, 1, {...source, encoding:'text', content, bytes:5}), reply(2, 1, null, 'check failed', !passed)], python);
      const checks = frames.filter(frame => frame.callback === 'check');
      assert.equal(checks.length, 1);
      assert.deepEqual(checks[0].source, source);
      assert.equal(checks[0].passed, passed);
      assert.deepEqual(checks[0].observation, {kind:'contrast', outcome});
      assert.equal(!!frames.at(-1).result.error, !passed);
    }
  });

  test(`regression replays original, variants and shrunk failure (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const generate = python ? `
suite = dial.regression(lambda x: x < 5, [2], dial.gen.int(0, 10))
replay = suite['test']
suite['counterexample']` : `
var suite = await dial.regression(async x => x < 5, [2], {gen:dial.gen.int(0, 10)});
var replay = suite.test; suite.counterexample`;
    const check = (py, js) => python ? `replay('limit', lambda x: ${py})` : `await replay('limit', async x => ${js})`;
    const frames = run([cell(0, install), cell(1, generate),
      cell(2, check('x != 2', 'x !== 2')), reply(1, 2, null, 'check failed', true),
      cell(3, check('x != 5', 'x !== 5')), reply(2, 3, null, 'check failed', true),
      cell(4, check('x != 10', 'x !== 10')), reply(3, 4, null, 'check failed', true),
      cell(5, check('0 <= x <= 10', 'x >= 0 && x <= 10')), reply(4, 5, null)], python);
    assert.equal(frames[1].result.error, null);
    assert.equal(frames[1].result.value, '5');
    const checks = frames.filter(f => f.callback === 'check');
    assert.deepEqual(checks.map(c => c.passed), [false, false, false, true]);
    assert.ok(checks.every(c => c.observation.kind === 'regression' && c.observation.runs > 0));
  });

  test(`regression rejects missing verdicts and timed-out replays (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    for (const timeout of [false, true]) {
      const generate = python
        ? `s = dial.regression(lambda x: ${timeout ? 'True' : 'None'}, [1], dial.gen.int(), timeout=${timeout ? -1 : 10})\ns['passed']`
        : `var s = await dial.regression(x => ${timeout ? 'true' : 'undefined'}, [1], {gen:dial.gen.int(), timeoutMs:${timeout ? -1 : 10000}}); s.passed`;
      const replay = python ? "s['test']('strict')" : "await s.test('strict')";
      const frames = run([cell(0, install), cell(1, generate), cell(2, replay), reply(1, 2, null, 'check failed', true)], python);
      assert.equal(frames[1].result.value, python ? 'False' : 'false');
      assert.equal(frames[2].passed, false);
      assert.ok(frames[3].result.error);
    }
  });

  test(`portable search shrinks counterexamples and compare finds disagreements (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const sum = python
      ? "r = dial.search(lambda xs: sum(xs) < 50, dial.gen.array(dial.gen.int(0, 100)))\n[r['passed'], r['counterexample']]"
      : "const r = await dial.search(xs => xs.reduce((a, b) => a + b, 0) < 50, {gen: dial.gen.array(dial.gen.int(0, 100))}); JSON.stringify([r.passed, r.counterexample])";
    const differ = python
      ? "c = dial.compare(lambda x: abs(x), lambda x: x, dial.gen.int())\n[c['passed'], c['counterexample']]"
      : "const c = await dial.compare(x => Math.abs(x), x => x, {gen: dial.gen.int()}); JSON.stringify([c.passed, c.counterexample])";
    const agree = python
      ? "dial.compare(lambda s: s.upper().lower(), lambda s: s.lower(), dial.gen.string(alphabet='abC'), runs=50)['passed']"
      : "(await dial.compare(s => s.toUpperCase().toLowerCase(), s => s.toLowerCase(), {gen: dial.gen.string({alphabet: 'abC'}), runs: 50})).passed";
    const frames = run([cell(0, install), cell(1, sum), cell(2, differ), cell(3, agree)], python);
    const results = frames.filter(frame => frame.result).map(frame => frame.result);
    assert.equal(results[1].error, null);
    assert.match(results[1].value, python ? /\[False, \[50\]\]/ : /\[false,\[50\]\]/);
    assert.match(results[2].value, python ? /\[False, -1\]/ : /\[false,-1\]/);
    assert.match(results[3].value, python ? /True/ : /true/);
    assert.equal(frames.filter(frame => frame.callback).length, 0);
  });

  test(`portable lines page through large files exactly (${python ? 'Python' : 'Node'})`, () => {
    const install = fs.readFileSync(path.join(__dirname, python ? 'portable.py' : 'portable.js'), 'utf8');
    const code = python ? "list(dial.lines('big.jsonl'))" : "const out = []; for await (const line of dial.lines('big.jsonl')) out.push(line); out";
    const frames = run([cell(0, install), cell(1, code),
      reply(1, 1, {content:'a\nb\r\n', lines:2, next_offset:3}),
      reply(2, 1, {content:'c\u2028d', lines:1, next_offset:null})], python);
    const calls = frames.filter(frame => frame.callback);
    assert.deepEqual(calls.map(call => call.arguments.offset), [1, 3]);
    assert.ok(calls.every(call => call.arguments.format === 'text' && call.arguments.path === 'big.jsonl'));
    const result = frames.filter(frame => frame.result).at(-1).result;
    assert.equal(result.error, null);
    assert.match(result.value, python ? /\['a', 'b', 'c\\u2028d'\]/ : /\[\s*'a',\s*'b',\s*'c\u2028d'\s*\]/);
  });

  if (python) test('Python module hints require a direct missing import, not a message match', () => {
    const frames = run([cell(1, 'import _dial_missing_fixture'),
      cell(2, `raise ImportError("No module named '_dial_missing_fixture'")`),
      cell(3, `exec(compile('import _dial_missing_fixture', 'dependency.py', 'exec'))`)], true);
    assert.equal(frames.length, 3);
    assert.match(frames[0].result.error, /ModuleNotFoundError: No module named '_dial_missing_fixture'/);
    assert.match(frames[0].result.error, /sys\.executable/);
    for (const frame of frames.slice(1)) assert.doesNotMatch(frame.result.error, /\[dial\]/);
  });

  if (python) test('Python await misuse names synchronous helpers without repeating effects', () => {
    const install = fs.readFileSync(path.join(__dirname, 'portable.py'), 'utf8');
    const frames = run([cell(0, install), cell(1, "data = await dial.readBytes('source.bin')"),
      reply(1, 1, {content:'AP8='}), cell(2, "await b'x'  # await dial.readBytes('source.bin')")], true);
    const results = frames.filter(frame => frame.result).map(frame => frame.result);
    assert.match(results[1].error, /TypeError: .*bytes.*await/);
    assert.match(results[1].error, /synchronous.*omit await.*already ran/);
    assert.doesNotMatch(results[2].error, /\[dial\]/);
    assert.equal(frames.filter(frame => frame.callback).length, 1);
  });

  if (python) test('Python names the dial. form of a bare portable helper', () => {
    const install = fs.readFileSync(path.join(__dirname, 'portable.py'), 'utf8');
    const frames = run([cell(0, install), cell(1, "readText('x')"), cell(2, 'undefined_name'),
      cell(3, `exec(compile('readText', 'dependency.py', 'exec'))`)], true);
    const results = frames.filter(frame => frame.result).map(frame => frame.result);
    assert.match(results[1].error, /use dial\.readText\(\.\.\.\)/);
    assert.match(results[2].diagnostic, /NameError: name 'undefined_name'.*Python namespace/);
    assert.doesNotMatch(results[3].diagnostic, /Python namespace/);
    assert.doesNotMatch(results[3].error, /use dial\.readText/);
    assert.doesNotMatch(results[2].error, /\[dial\]/);
  });

  if (python) test('Python import dial binds the same portable helpers', () => {
    const install = fs.readFileSync(path.join(__dirname, 'portable.py'), 'utf8');
    const frames = run([cell(0, 'helpers = None'), cell(1, install), cell(2, 'helpers = dial'),
      cell(3, "import dial\nfrom dial import readText\n[dial is helpers, readText.__self__ is helpers]")], true);
    const results = frames.filter(frame => frame.result).map(frame => frame.result);
    assert.equal(results[3].error, null);
    assert.equal(results[3].value, '[True, True]');
  });

  if (python) test('Python import dial keeps an existing dial module', () => {
    const install = fs.readFileSync(path.join(__dirname, 'portable.py'), 'utf8');
    const frames = run([cell(0, "import sys, types\nreal = types.ModuleType('dial')\nsys.modules['dial'] = real"),
      cell(1, install), cell(2, "import dial\ndial is real")], true);
    const results = frames.filter(frame => frame.result).map(frame => frame.result);
    assert.equal(results[2].error, null);
    assert.equal(results[2].value, 'True');
  });
}

test('Python shorthand preserves dictionary/keyword calls, validation and controller denial', () => {
  const parameters = { path: 'summary.csv', content: 'a,b\n' };
  const output = run([
    cell(1, 'tool.fixture({"path": "summary.csv", "content": "a,b\\n"})["data"]'),
    reply(1, 1, 42),
    cell(2, 'tool.fixture(path="summary.csv", content="a,b\\n")["data"]'),
    reply(2, 2, 42),
    cell(3, 'tool.fixture()["data"]'), reply(3, 3, 42),
    cell(4, 'tool.fixture({"path": "left"}, path="right")'),
    cell(5, 'tool.fixture(["not", "an", "object"])'),
    cell(6, 'tool.fixture({"path": "denied"})'),
    reply(4, 6, { reason: 'fixture' }, 'fixture denied', true),
    cell(7, '40 + 2'),
  ], true);
  const results = output.filter(frame => frame.result).map(frame => frame.result);
  assert.equal(results.length, 7);
  for (const result of [...results.slice(0, 3), results[6]]) {
    assert.equal(result.error, null);
    assert.equal(result.value, '42');
  }
  assert.match(results[3].error, /object or keyword arguments, not both/);
  assert.match(results[4].error, /arguments must be an object/);
  assert.match(results[5].error, /fixture denied/);
  assert.deepEqual(results[5].tool_error.data, { reason: 'fixture' });
  assert.deepEqual(output.filter(frame => frame.callback).map(frame => ({
    name: frame.name, arguments: frame.arguments, operation: frame.operation_id,
  })), [
    { name: 'fixture', arguments: parameters, operation: 1 },
    { name: 'fixture', arguments: parameters, operation: 2 },
    { name: 'fixture', arguments: {}, operation: 3 },
    { name: 'fixture', arguments: { path: 'denied' }, operation: 6 },
  ]);
});

test('callbacks wait for delayed replies after Node makes stdin nonblocking', { timeout: 5000 }, async t => {
  const child = spawn(process.execPath, [path.join(__dirname, 'driver.cjs')], {
    stdio: ['pipe', 'pipe', 'pipe', 'pipe'],
  });
  t.after(() => child.kill());
  const frames = [];
  let stderr = '';
  child.stderr.on('data', chunk => { stderr += chunk; });
  const lines = require('node:readline').createInterface({ input: child.stdio[3] });
  lines.on('line', line => {
    const frame = JSON.parse(line);
    frames.push(frame);
    if (frame.callback) setTimeout(() => child.stdin.end(JSON.stringify(reply(frame.callback_id, frame.operation_id, 42)) + '\n'), 50);
  });
  child.stdin.write(JSON.stringify(cell(1, "var input = (await import('node:process')).stdin; tool.call('fixture').data")) + '\n');
  const status = await new Promise((resolve, reject) => { child.once('error', reject); child.once('close', resolve); });
  assert.equal(status, 0, stderr);
  assert.equal(frames.length, 2);
  assert.equal(frames[1].result.error, null);
  assert.equal(frames[1].result.value, '42');
});

test('real REPL starts, keeps lexical declarations/await, reports errors and recovers', () => {
  const output = run([
    cell(1, 'const saved = await Promise.resolve(40); let counter = 1; class Box {};'),
    cell(2, 'saved + ++counter'),
    cell(3, 'throw new Error("sync failure")'),
    cell(4, 'await Promise.reject(new Error("await failure"))'),
    cell(5, 'const ='),
    cell(6, 'saved + counter'),
    cell(7, 'new Box() instanceof Box'),
  ]);
  assert.equal(output.length, 7);
  assert.equal(output[0].result.error, null);
  assert.equal(output[1].result.value, '42');
  assert.match(output[2].result.error, /sync failure/);
  assert.match(output[3].result.error, /await failure/);
  assert.match(output[4].result.error, /SyntaxError/);
  assert.match(output[4].result.diagnostic, /^SyntaxError:/);
  assert.equal(output[4].result.node_version, process.versions.node);
  assert.equal(output[5].result.value, '42');
  assert.equal(output[6].result.value, 'true');
});

test('cell imports resolve project packages and guide nested dependency lookup', t => {
  const cwd = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'dial-imports-'));
  t.after(() => fs.rmSync(cwd, { recursive: true, force: true }));
  for (const [dir, name, value] of [['.', 'dial-root-fixture', 40], ['app', 'dial-child-fixture', 2]]) {
    const pkg = path.join(cwd, dir, 'node_modules', name);
    fs.mkdirSync(pkg, { recursive: true });
    fs.writeFileSync(path.join(pkg, 'index.js'), `module.exports = ${value};`);
  }
  const results = run([
    cell(1, "require('dial-root-fixture')"),
    cell(2, "require('crypto')"),
    cell(3, "var rootValue = (await import('dial-root-fixture')).default; rootValue"),
    cell(4, "await import('dial-child-fixture')"),
    cell(5, "rootValue + (await import('node:module')).createRequire(path.resolve('app/package.json'))('dial-child-fixture')"),
  ], false, cwd).map(frame => frame.result);
  assert.match(results[0].error, /await import\('dial-root-fixture'\)/);
  assert.match(results[1].error, /await import\('node:crypto'\)/);
  assert.equal(results[2].value, '40', results[2].error);
  assert.match(results[3].error, /workspace root.*createRequire/);
  assert.equal(results[4].value, '42', results[4].error);
});

test('Python missing package hint suggests a kernel-local availability probe', () => {
  const [frame] = run([cell(1, 'import dial_missing_fixture_739')], true);
  assert.match(frame.result.error, /importlib\.util\.find_spec/);
});

test('withheld globals and redeclarations explain the persistent namespace', () => {
  const output = run([
    cell(1, 'process.version'),
    cell(2, "const proc = await import('node:process'); typeof proc.version"),
    cell(3, 'const proc = 1'),
    cell(4, 'undefinedThing'),
  ]);
  assert.equal(output.length, 4);
  for (const frame of output) assert.equal(frame.result.backend, 'node');
  assert.match(output[0].result.error, /ReferenceError: process is not defined[\s\S]*await import\('node:process'\)/);
  assert.equal(output[1].result.value, "'string'");
  assert.match(output[2].result.error, /already been declared[\s\S]*Top-level declarations persist across cells[\s\S]*Use `var`/);
  assert.match(output[3].result.error, /undefinedThing is not defined/);
  assert.doesNotMatch(output[3].result.error, /\[dial\]/);
});

test('tool.batch is a promise-compatible array: sync indexing, await, then and catch', () => {
  const output = run([
    cell(1, "const pending = tool.batch([{name:'read',args:{path:'a'}}]); [pending.length, typeof pending.catch, await pending.then(rows => rows[0].text)]"),
    reply(1, 1, [{ is_error: false, text: 'ok', data: 1, status: 'ok' }]),
    cell(2, "tool.batch([{name:'read',args:{path:'b'}}]).catch(error => error.message)"),
    reply(2, 2, null, 'batch denied', true),
  ]);
  const results = Object.fromEntries(output.filter(frame => frame.result).map(frame => [frame.id, frame.result]));
  assert.match(results[1].value, /\[ 1, 'function', 'ok' \]/);
  assert.match(results[2].value, /'batch denied'/);
});

test('Python diagnoses pre-3.10 Path.parents slicing, not similar type errors', () => {
  const results = run([cell(1, 'from pathlib import Path; p = Path("a/b"); p.parents[:1]'),
    cell(2, 'slice(1) < 0'), cell(3, 'list(p.parents)[:1]')], true).map(frame => frame.result);
  assert.match(results[1].python_version, /^3\.\d+\.\d+$/);
  if (Number(results[1].python_version.split('.')[1]) < 10) {
    assert.match(results[0].error, /TypeError:[\s\S]*list\(path\.parents\)/);
  } else {
    assert.equal(results[0].error, null);
  }
  assert.doesNotMatch(results[1].error, /Path\.parents/);
  assert.equal(results[2].error, null);
});

test('Python tracebacks keep user frames and drop the kernel harness frames', () => {
  const output = run([cell(1, "def boom():\n    raise ValueError('boom')\nboom()")], true);
  const error = output[0].result.error;
  assert.match(error, /File "<dial-kernel>", line 2, in boom[\s\S]*ValueError: boom/);
  assert.doesNotMatch(error, /File "<string>"/);
  assert.doesNotMatch(error, /in execute/);
});

test('all wire boundaries repair lone surrogates without damaging emoji or literal escapes', () => {
  const output = run([
    cell(1, 'console.log("x".repeat(19999) + "😀"); console.error("x".repeat(19999) + "😀")'),
    cell(2, '"x".repeat(19998) + "😀"'), // inspect adds an opening quote before truncation
    cell(3, 'throw { stack: "😀" + "x".repeat(19999) }'), // tail slice starts at low surrogate
    cell(4, 'tool.call("test", {"\\ud800": "\\udfff", emoji: "😀", literal: "\\\\ud800"})'),
    reply(1, 4, null),
    cell(5, '__dial_display__("x".repeat(19999) + "😀" + "\\ud800")'),
    reply(2, 5, null),
    cell(6, 'tool.call("denied")'),
    reply(3, 6, { nested: '\ud800' }, 'denied', true),
  ]);
  const results = output.filter(frame => frame.result).map(frame => frame.result);
  assert.match(results[0].stdout, /\ufffd/);
  assert.match(results[0].stderr, /\ufffd/);
  assert.match(results[1].value, /\ufffd/);
  assert.match(results[2].error, /^\ufffd/);
  const args = output.find(frame => frame.callback === 'tool').arguments;
  assert.deepEqual(args, { '\ufffd': '\ufffd', emoji: '😀', literal: '\\ud800' });
  assert.equal(results[5].tool_error.data.nested, '\ufffd');
  assert.match(output.find(frame => frame.callback === 'display').text, /😀\ufffd$/);
});

for (const python of [false, true]) {
  test(`listed window screenshot uses the approved ID chain (${python ? 'Python' : 'JS'})`, () => {
    const source = fs.readFileSync(path.join(__dirname, '../../../../../dial-computer/src/computer/js', python ? 'prelude.py' : 'prelude.js'), 'utf8');
    const code = python ? "w = (await computer.windows())[0]\nassert w['width'] == 10\nawait w.screenshot()\nawait w.capture(silent=True)" : 'const [w] = await computer.windows(); if (w.width !== 10) throw Error("lost geometry"); await w.screenshot(); await w.capture({silent:true})';
    const output = run([cell(1, source), cell(2, code), reply(1, 2, { value: [{ id: '7', width: 10 }] }), reply(2, 2, { value: 'captured' }), reply(3, 2, { value: 'captured' })], python);
    assert.equal(output.find(frame => frame.id === 2 && frame.result).result.error, null);
    const calls = output.filter(frame => frame.callback === 'prelude');
    assert.deepEqual(calls.at(-1).parameters.chain,
      [{ method: 'window', args: ['7'] }, { method: 'screenshot', args: [{ silent: true }] }]);
    assert.deepEqual(calls.at(-2).parameters.chain,
      [{ method: 'window', args: ['7'] }, { method: 'screenshot', args: [] }]);
  });

  test(`actual ${python ? 'Python' : 'JS'} computer prelude consumes raw bridge values/text/images and propagates denial`, () => {
    const source = fs.readFileSync(path.join(__dirname, '../../../../../dial-computer/src/computer/js', python ? 'prelude.py' : 'prelude.js'), 'utf8');
    const windows = [{ id: '7', app: 'Editor', title: 'Document' }];
    const artifact = { data: 'aW1hZ2U=', encoding: 'base64', media_type: 'image/png' };
    const output = run([
      cell(1, source),
      cell(2, 'await computer.windows()'), reply(1, 2, { value: windows }),
      cell(3, 'await computer.capabilities()'), reply(2, 3, { backend: 'fixture', screenshot: true }),
      cell(4, 'await computer.run("display(42); 19")'),
      reply(3, 4, { value: 19, text: 'host display', screenshots: 1, artifact }),
      ...(!python ? [reply(4, 4, null)] : []),
      cell(5, 'await computer.window(7)'), reply(python ? 4 : 5, 5, { value: windows[0] }),
      cell(6, 'await computer.screenshot()'), reply(python ? 5 : 6, 6, { value: artifact, artifact }),
      cell(7, 'await computer.run("denied")'), reply(python ? 6 : 7, 7, null, 'denied by confirm', true),
      cell(8, 'await computer.run("0")'), reply(python ? 7 : 8, 8, { value: 0 }),
      cell(9, 'await computer.run("malformed")'), reply(python ? 8 : 9, 9, 'not an object'),
    ], python);
    const results = output.filter(frame => frame.result).map(frame => frame.result);
    assert.equal(results.length, 9);
    assert.equal(results[0].error, null);
    assert.match(results[1].value, /Document/);
    assert.match(results[2].value, /fixture/);
    assert.equal(results[3].value, '19');
    if (python) assert.match(results[3].stdout, /host display/);
    else assert.equal(output.find(frame => frame.callback === 'display').text, 'host display');
    assert.match(results[4].value, /7/);
    assert.match(results[5].value, /aW1hZ2U=/);
    assert.match(results[6].error, /denied by confirm/);
    assert.equal(results[7].value, '0');
    assert.match(results[8].error, /invalid response/);
    const calls = output.filter(frame => frame.callback === 'prelude');
    assert.ok(calls.every(frame => frame.name === 'computer'));
    assert.equal(calls[0].parameters.chain[0].method, 'windows');
  });
}

test('throwing falsy values is still a failed cell and leaves the REPL usable', () => {
  const output = run([
    cell(1, 'throw null'), cell(2, 'throw undefined'), cell(3, 'throw 0'),
    cell(4, 'throw ""'), cell(5, 'await Promise.reject(null)'), cell(6, 'await Promise.reject(undefined)'),
    cell(7, 'await Promise.reject(0)'), cell(8, '21 * 2'),
  ]);
  assert.deepEqual(output.slice(0, 7).map(frame => frame.result.error), ['null', 'undefined', '0', '', 'null', 'undefined', '0']);
  assert.equal(output[7].result.value, '42');
});

for (const python of [false, true]) {
  test(`${python ? 'Python' : 'JS'} stream retention counters disclose bounded loss`, () => {
    const code = python ? 'print("x" * 12500); print("x" * 12500)' : 'console.log("x".repeat(12500)); console.log("x".repeat(12500))';
    const result = run([cell(1, code)], python)[0].result;
    assert.equal(result.output_integrity.original_bytes, 25002);
    assert.equal(result.output_integrity.retained_bytes, 20000);
    assert.match(result.stdout, /truncated/);
  });
}

test('tool.batch sends one ordered batch callback and falls back to serial calls when refused', () => {
  const output = run([
    cell(1, "(await tool.batch([{ name: 'read', args: { path: 'a' } }, { name: 'grep' }])).map(r => r.data).join(',')"),
    reply(1, 1, [{ text: '', data: 1, is_error: false }, { text: '', data: 2, is_error: false }]),
    cell(2, "tool.batch([{ name: 'x', args: { n: 1 } }, { name: 'y' }]).map(r => r.is_error ? 'E' : r.data).join(',')"),
    reply(2, 2, { code: 'unsupported_batch', executed: false }, 'batch not supported', true),
    reply(3, 2, 'X'),
    reply(4, 2, null, 'denied', true),
    cell(3, "tool.batch([{ name: '' }])"),
    cell(4, 'tool.batch([])'),
  ]);
  const results = output.filter(frame => frame.result).map(frame => frame.result);
  assert.equal(results[0].value, "'1,2'");
  assert.equal(results[1].value, "'X,E'");
  assert.match(results[2].error, /entry 0: tool name must be a nonempty string/);
  assert.equal(results[3].value, '[]');
  assert.deepEqual(output.filter(frame => frame.callback).map(frame => ({ name: frame.name, arguments: frame.arguments })), [
    { name: 'dial.batch', arguments: { calls: [{ name: 'read', arguments: { path: 'a' } }, { name: 'grep', arguments: {} }] } },
    { name: 'dial.batch', arguments: { calls: [{ name: 'x', arguments: { n: 1 } }, { name: 'y', arguments: {} }] } },
    { name: 'x', arguments: { n: 1 } },
    { name: 'y', arguments: {} },
  ]);
});

test('Python tool.batch sends one ordered batch callback and falls back to serial calls when refused', () => {
  const output = run([
    cell(1, "','.join(str(r['data']) for r in tool.batch([{'name': 'read', 'args': {'path': 'a'}}, {'name': 'grep'}]))"),
    reply(1, 1, [{ text: '', data: 1, is_error: false }, { text: '', data: 2, is_error: false }]),
    cell(2, "','.join('E' if r['is_error'] else str(r['data']) for r in (await tool.batch([{'name': 'x', 'args': {'n': 1}}, {'name': 'y'}])))"),
    reply(2, 2, { code: 'unsupported_batch', executed: false }, 'batch not supported', true),
    reply(3, 2, 'X'),
    reply(4, 2, { reason: 'fixture' }, 'denied', true),
    cell(3, "tool.batch([{'name': ''}])"),
    cell(4, 'tool.batch([])'),
    cell(5, "tool.batch([{'name': 'a'}, {'name': 'b'}])"),
    reply(5, 5, [{ text: '', data: 1, is_error: false }]),
    cell(6, "tool.batch([{'name': 'a'}] * 129)"),
    cell(7, "tool.batch([{'name': 'a'}, {'name': 'b'}])"),
    reply(6, 7, null, 'cell callback limit exceeded', true),
  ], true);
  const results = output.filter(frame => frame.result).map(frame => frame.result);
  assert.equal(results[0].value, "'1,2'");
  assert.equal(results[1].value, "'X,E'");
  assert.match(results[2].error, /entry 0: tool name must be a nonempty string/);
  assert.equal(results[3].value, '[]');
  assert.match(results[4].error, /malformed tool.batch result/);
  assert.match(results[5].error, /at most 128/);
  assert.match(results[6].error, /cell callback limit exceeded/, 'only a refusal of the reserved name falls back');
  assert.deepEqual(output.filter(frame => frame.callback).map(frame => ({ name: frame.name, arguments: frame.arguments })), [
    { name: 'dial.batch', arguments: { calls: [{ name: 'read', arguments: { path: 'a' } }, { name: 'grep', arguments: {} }] } },
    { name: 'dial.batch', arguments: { calls: [{ name: 'x', arguments: { n: 1 } }, { name: 'y', arguments: {} }] } },
    { name: 'x', arguments: { n: 1 } },
    { name: 'y', arguments: {} },
    { name: 'dial.batch', arguments: { calls: [{ name: 'a', arguments: {} }, { name: 'b', arguments: {} }] } },
    { name: 'dial.batch', arguments: { calls: [{ name: 'a', arguments: {} }, { name: 'b', arguments: {} }] } },
  ]);
});

test('Python tool.batch entries count against the cell callback limit', () => {
  const frames = [cell(1, "r = tool.batch([{'name': 'a'}] * 128)\ntool.a()")];
  frames.push(reply(1, 1, Array.from({ length: 128 }, (_, n) => ({ text: '', data: n, is_error: false }))));
  const output = run(frames, true);
  const result = output.find(frame => frame.result).result;
  assert.match(result.error, /cell callback limit exceeded/);
  assert.equal(output.filter(frame => frame.callback).length, 1);
});
