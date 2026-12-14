// Static contract verification across Rust <-> TypeScript Tauri IPC and Desktop <-> Engine RPC.
// Prevents hand-mirrored wire names from silently drifting across crates or languages.
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import { parse as parseVue } from 'vue/compiler-sfc';

const SRC_DIR = path.dirname(fileURLToPath(import.meta.url));
const DESKTOP_ROOT = path.resolve(SRC_DIR, '..');
const RUST_SRC = path.join(DESKTOP_ROOT, 'src-tauri', 'src');
const APP_RS = path.join(RUST_SRC, 'app.rs');
const ENGINE_RS = path.join(RUST_SRC, 'engine.rs');
const ENGINE_RPC_SCHEMA = path.resolve(DESKTOP_ROOT, '..', '..', 'docs', 'rpc-schema.json');

function walkFiles(dir, exts) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walkFiles(full, exts));
    else if (exts.some((ext) => entry.name.endsWith(ext))) out.push(full);
  }
  return out;
}

function registeredTauriCommands(appRsText) {
  const match = appRsText.match(/tauri::generate_handler!\[([\s\S]*?)\]/);
  assert.ok(match, 'tauri::generate_handler![...] block must exist in app.rs');
  const commands = new Set();
  for (const raw of match[1].split(',')) {
    const cleaned = raw.replace(/\/\/[^\n]*/g, '').trim();
    if (!cleaned) continue;
    const leaf = cleaned.split('::').pop();
    if (leaf) commands.add(leaf);
  }
  return commands;
}

function captures(text, pattern) {
  return [...text.matchAll(pattern)].map((m) => m[1]);
}

// Method names in the `(Purpose::X, "method", params)` tuples that `Command::request` returns.
function commandMethods(engineRsText) {
  return captures(engineRsText, /\(\s*Purpose::\w+,\s*"([a-z0-9_]+)"/g);
}

// Method names passed straight to an `rpc("method", ...)` or `engine.rpc("method", ...)` call.
function directRpcMethods(rustText) {
  return captures(rustText, /\brpc\(\s*"([a-z0-9_]+)"/g);
}

// Method names the UI may call through `engine_call`: the `("method", seconds)` rows of `ENGINE_CALLS`.
function engineCallMethods(appRsText) {
  const list = appRsText.match(/const ENGINE_CALLS\b[^=]*=\s*&\[([\s\S]*?)\n\];/);
  assert.ok(list, 'const ENGINE_CALLS: &[...] = &[...]; must exist in app.rs');
  return captures(list[1], /\(\s*"([a-z0-9_]+)"\s*,\s*\d+\s*\)/g);
}

// Literal methods passed through the frontend helper must also exist in the Tauri allowlist.
function frontendEngineMethods(text) {
  return captures(text, /\b(?:engineCall|tryEngine)(?:<[^()]*?>)?\(\s*['"]([a-z0-9_]+)['"]/g);
}

// These actions select from a string-literal union declared at the call site.
function unionValues(parameter) {
  const type = parameter.type;
  if (!type || !ts.isUnionTypeNode(type)) return [];
  return type.types.flatMap(node => ts.isLiteralTypeNode(node) && ts.isStringLiteral(node.literal) ? [node.literal.text] : []);
}

function invokedCommands(text, bridge) {
  const source = ts.createSourceFile('ipc.ts', text, ts.ScriptTarget.Latest, true);
  const names = [];
  function visit(node) {
    if (ts.isCallExpression(node) && ts.isIdentifier(node.expression) && node.arguments.length) {
      const name = node.expression.text;
      const target = node.arguments[0];
      if (name === 'invoke' || (bridge && (name === 'call' || name === 'withProgress'))) {
        if (ts.isStringLiteral(target)) names.push(target.text);
        else if (!(bridge && name === 'invoke' && ts.isIdentifier(target) && target.text === 'command')) {
          let owner = node.parent;
          while (owner && !ts.isFunctionLike(owner)) owner = owner.parent;
          const parameter = owner?.parameters.find(p => ts.isIdentifier(p.name) && ts.isIdentifier(target) && p.name.text === target.text);
          const choices = parameter ? unionValues(parameter) : [];
          assert.ok(choices.length, `Cannot resolve Tauri IPC target: ${target.getText(source)}`);
          names.push(...choices);
        }
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
  return names;
}

function* templateExpressions(node) {
  if (!node) return;
  for (const prop of node.props ?? []) {
    if (prop.exp) yield prop.exp.content;
    if (prop.arg && !prop.arg.isStatic) yield prop.arg.content;
  }
  if (typeof node.content?.content === 'string') yield node.content.content;
  for (const child of node.children ?? []) yield* templateExpressions(child);
}

function vueSources(text, filename) {
  const { descriptor, errors } = parseVue(text, { filename });
  assert.deepEqual(errors, [], `Cannot parse ${filename}`);
  return [descriptor.script?.content ?? '', descriptor.scriptSetup?.content ?? '',
    ...templateExpressions(descriptor.template?.ast)];
}

test('the IPC extractor covers typed, wrapped and union-dispatched calls', () => {
  assert.deepEqual(invokedCommands(`invoke<{reply: import("./types").Reply; code: number}>("search");
    call("stop", args); withProgress<string>("engine_update", {}, report);
    function send(action: 'start' | 'cancel') { invoke(action, args); }`, true),
  ['search', 'stop', 'engine_update', 'start', 'cancel']);
  assert.throws(() => invokedCommands('withProgress(target, {}, report)', true), /Cannot resolve/);
  assert.throws(() => invokedCommands('invoke(target)', false), /Cannot resolve/);
  const sources = vueSources(`<template><button @click="invoke('stop')">invoke('text_only')</button></template>`, 'Fixture.vue');
  assert.deepEqual(sources.flatMap(source => invokedCommands(source, false)), ['stop']);
});

test('registered Tauri commands and frontend invoke targets agree in both directions', () => {
  const registered = registeredTauriCommands(fs.readFileSync(APP_RS, 'utf8'));
  assert.ok(registered.size > 50, `expected >50 registered commands, found ${registered.size}`);
  const used = new Set();
  const missing = [];
  for (const file of walkFiles(SRC_DIR, ['.ts', '.vue'])) {
    const text = fs.readFileSync(file, 'utf8');
    const rel = path.relative(SRC_DIR, file).split(path.sep).join('/');
    const sources = rel.endsWith('.vue') ? vueSources(text, rel) : [text];
    for (const cmd of sources.flatMap(source => invokedCommands(source, rel === 'bridge.ts'))) {
      used.add(cmd);
      if (!registered.has(cmd)) missing.push(`${rel}: ${cmd}`);
    }
  }
  assert.deepEqual(missing, [], `Frontend calls unregistered Tauri command(s):\n${missing.join('\n')}`);
  assert.deepEqual([...registered].filter(cmd => !used.has(cmd)), [], 'Registered Tauri commands without a frontend caller');
});

test('the engine method extractors find renamed methods in each form Desktop sends them', () => {
  assert.deepEqual(
    commandMethods(`Self::Abort => (Purpose::Abort, "abort", json!({})),
      Self::ListSessions => (
          Purpose::Sessions,
          "list_sessionz",
          json!({ "limit": SESSION_PAGE }),
      ),`),
    ['abort', 'list_sessionz'],
  );
  assert.deepEqual(
    directRpcMethods(`rpc("set_modle", json!({}))?;
      tab.engine.as_ref().ok_or("Dial is not connected")?.rpc(
          "delete_local_model",
          serde_json::json!({}),
      )?`),
    ['set_modle', 'delete_local_model'],
  );
  assert.deepEqual(
    engineCallMethods(`const ENGINE_CALLS: &[(&str, u64)] = &[
    ("usage", 60),
    // Slash commands.
    ("runtime_updat", 1800),
];`),
    ['usage', 'runtime_updat'],
  );
  assert.deepEqual(
    frontendEngineMethods(`engineCall<T>("runtime_updat", params, root, scope); tryEngine('set_modle');`),
    ['runtime_updat', 'set_modle'],
  );
});

test('frontend engine helpers only call methods registered in the Tauri allowlist', () => {
  const allowed = new Set(engineCallMethods(fs.readFileSync(APP_RS, 'utf8')));
  const missing = [];
  let checked = 0;
  for (const file of walkFiles(SRC_DIR, ['.ts', '.vue'])) {
    for (const method of frontendEngineMethods(fs.readFileSync(file, 'utf8'))) {
      checked++;
      if (!allowed.has(method)) missing.push(`${path.relative(DESKTOP_ROOT, file)}: ${method}`);
    }
  }
  assert.ok(checked > 50, `expected >50 literal helper calls, found ${checked}`);
  assert.deepEqual(missing, [], `Frontend calls unlisted engine methods:\n${missing.join('\n')}`);
});

test('every RPC method Desktop sends exists in dial docs/rpc-schema.json', (t) => {
  if (!fs.existsSync(ENGINE_RPC_SCHEMA)) {
    t.skip('monorepo docs/rpc-schema.json not present');
    return;
  }
  const schema = JSON.parse(fs.readFileSync(ENGINE_RPC_SCHEMA, 'utf8'));
  const requestVariants = schema?.$defs?.request?.oneOf ?? [];
  const declared = new Set(
    requestVariants
      .map((variant) => variant?.properties?.method?.const)
      .filter((name) => typeof name === 'string'),
  );
  assert.ok(declared.size > 40, `expected >40 RPC methods in schema, found ${declared.size}`);

  const unknown = [];
  const check = (file, methods) => {
    for (const method of methods) {
      if (!declared.has(method)) unknown.push(`${path.relative(DESKTOP_ROOT, file)}: ${method}`);
    }
  };

  const rpcCallPattern = /\bworkspace_rpc(?:_scoped)?\([\s\S]{0,160}?"([a-z0-9_]+)"/g;
  for (const file of walkFiles(RUST_SRC, ['.rs'])) {
    const text = fs.readFileSync(file, 'utf8');
    check(file, captures(text, rpcCallPattern));
    // Test doubles may answer made-up methods; only shipped code is held to the schema.
    const isTest = path.relative(RUST_SRC, file).split(path.sep).some((part) => /^tests(\.rs)?$/.test(part));
    if (!isTest) check(file, directRpcMethods(text));
  }

  // A pattern that stops matching must fail here instead of passing with nothing checked.
  const engineRs = fs.readFileSync(ENGINE_RS, 'utf8');
  const commands = commandMethods(engineRs);
  assert.ok(commands.length > 30, `expected >30 Command::request methods in engine.rs, found ${commands.length}`);
  check(ENGINE_RS, commands);
  const direct = directRpcMethods(engineRs);
  assert.ok(direct.length > 4, `expected >4 rpc("method") calls in engine.rs, found ${direct.length}`);

  const engineCalls = engineCallMethods(fs.readFileSync(APP_RS, 'utf8'));
  assert.ok(engineCalls.length > 80, `expected >80 ENGINE_CALLS methods in app.rs, found ${engineCalls.length}`);
  check(APP_RS, engineCalls);

  assert.deepEqual(
    unknown,
    [],
    `Desktop calls RPC method(s) missing from docs/rpc-schema.json:\n${unknown.join('\n')}`,
  );
});
