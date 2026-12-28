// Every confirmation, action verb and status word in the app is classified in dev/audit/wording.json.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';
import { parse } from 'vue/compiler-sfc';
import { reconcile } from '../scripts/ui-audit-inventory.mjs';

const root = new URL('.', import.meta.url);
const scope = JSON.parse(readFileSync(new URL('../dev/audit/wording.json', root), 'utf8'));
const VERB = /^(Stop|Cancel|Close|Remove|Delete|End|Clear|Discard)\b/;
// A whole label that is one of these has a shared word: Running, Done or Stopped.
const SYNONYM = /^(Working|In progress|Completed?|Finished|Succeeded|Cancell?ed|Aborted|Ended|Did not succeed)(…|\.)?$/;

/** The static text of a label; interpolations become `*`. Choices yield each side. */
function texts(node) {
  if (ts.isStringLiteralLike(node)) return [node.text];
  if (ts.isTemplateExpression(node)) return [node.head.text + node.templateSpans.map(s => `*${s.literal.text}`).join('')];
  if (ts.isConditionalExpression(node)) return [...texts(node.whenTrue), ...texts(node.whenFalse)];
  if (ts.isParenthesizedExpression(node)) return texts(node.expression);
  if (ts.isBinaryExpression(node)) {
    if (node.operatorToken.kind !== ts.SyntaxKind.PlusToken) return texts(node.right);
    const right = texts(node.right);
    return (texts(node.left).length ? texts(node.left) : ['*']).flatMap(a => (right.length ? right : ['*']).map(b => a + b));
  }
  return [];
}
const parseScript = text => ts.createSourceFile('wording.ts', text, ts.ScriptTarget.Latest, true);
const expression = text => parseScript(`(${text})`).statements[0].expression;

export function wording(file, text) {
  const found = { asks: [], actions: [], statuses: [] };
  const action = label => { if (VERB.test(label.trim())) found.actions.push(label.trim()); };
  const status = label => { if (SYNONYM.test(label.trim())) found.statuses.push(label.trim()); };
  const sfc = file.endsWith('.vue') ? parse(text).descriptor : null;
  for (const script of sfc ? [sfc.script, sfc.scriptSetup].filter(Boolean).map(b => b.content) : [text]) {
    (function visit(node) {
      if (ts.isCallExpression(node)) {
        const name = node.expression.getText().split('.').pop();
        const [, second, third] = node.arguments;
        if (name === 'ask' && node.arguments.length > 1) {
          const option = key => second.properties?.find(p => p.name?.getText() === key);
          const words = key => { const p = option(key); return p ? ts.isPropertyAssignment(p) ? texts(p.initializer) : ['*'] : []; };
          found.asks.push({ title: words('title').join(' / ') || '*', ok: words('okLabel').join(' / ') || (option('okLabel') ? '*' : '') });
        } else if (name === 'confirm' && third) {
          found.asks.push({ title: texts(second).join(' / ') || '*', ok: texts(third).join(' / ') || '*' });
        }
      }
      if (ts.isPropertyAssignment(node) && node.name.getText() === 'label') texts(node.initializer).forEach(action);
      if (ts.isStringLiteralLike(node)) status(node.text);
      ts.forEachChild(node, visit);
    })(parseScript(script));
  }
  (function visit(node) {
    if (node.type === 2) status(node.content);
    if (node.type === 5) {
      (function strings(n) { if (ts.isStringLiteralLike(n)) status(n.text); ts.forEachChild(n, strings); })(expression(node.content.loc.source));
    }
    if (node.tag === 'button') {
      const accessible = node.props.filter(p => (p.name === 'aria-label' && p.value) || (p.name === 'bind' && p.arg?.content === 'aria-label'));
      for (const p of accessible) (p.value ? [p.value.content] : texts(expression(p.exp.loc.source))).forEach(action);
      const visible = node.children.filter(c => (c.type === 2 && c.content.trim()) || c.type === 5);
      if (visible.length === 1) {
        const [only] = visible;
        (only.type === 2 ? [only.content.replace(/\s+/g, ' ')] : texts(expression(only.content.loc.source))).forEach(action);
      }
    }
    (node.children ?? []).forEach(visit);
  })(sfc?.template?.ast ?? {});
  return found;
}

const files = readdirSync(root, { recursive: true }).map(f => f.replaceAll('\\', '/')).filter(f => /\.(vue|ts)$/.test(f)).sort();
const all = files.map(file => ({ file, ...wording(file, readFileSync(new URL(file, root), 'utf8')) }));
const unique = list => [...new Set(list)].sort();

test('every confirmation says why it asks, and its button repeats the action in its title', () => {
  const asks = all.flatMap(({ file, asks }) => asks.map(ask => ({ file, ...ask })));
  reconcile('confirmations', unique(asks.map(a => `${a.file}: ${a.title}`)), Object.values(scope.confirmations).flat());
  for (const { file, title, ok } of asks) {
    assert(ok, `${file}: “${title}” needs an okLabel that names the action`);
    const verb = VERB.exec(title)?.[1];
    if (verb && !title.includes(' / ')) assert(ok.startsWith(verb), `${file}: “${title}” is confirmed with “${ok}”`);
  }
});

test('Stop, Cancel, Close, Remove, Delete, End, Clear and Discard labels are classified', () => {
  const labels = unique(all.flatMap(f => f.actions));
  reconcile('action labels', labels, Object.values(scope.actions).flat());
  for (const [verb, listed] of Object.entries(scope.actions)) {
    for (const label of listed) assert(label.startsWith(verb), `${label} is listed under ${verb}`);
  }
});

test('a status uses the shared word unless its exception is recorded', () => {
  reconcile('status synonyms', unique(all.flatMap(({ file, statuses }) => statuses.map(s => `${file}: ${s}`))), Object.keys(scope.statusExceptions));
});

test('the wording scan sees choices, templates and confirmations', () => {
  assert.deepEqual(wording('a.vue', `<script setup lang="ts">
    const s = busy ? 'Completed' : 'Done';
    void ask('x', { title: 'Stop job', okLabel: \`Stop \${n}\` });
    const items = [{ label: 'Close ' + n }];
  </script><template><button aria-label="Remove file">{{ on ? 'Stop' : 'Start' }}</button><p>In progress</p></template>`),
  { asks: [{ title: 'Stop job', ok: 'Stop *' }], actions: ['Close *', 'Remove file', 'Stop'], statuses: ['Completed', 'In progress'] });
});
