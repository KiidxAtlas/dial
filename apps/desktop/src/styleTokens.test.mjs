import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';

// Colours and font sizes come from the tokens in styles.css. These files still hold raw values
// (media backdrops, shadows, markers drawn over other apps, em sizes); the counts may only shrink.
// Lower a count here when you remove one. Do not raise one or add a file: use a token instead.
const ALLOWED = JSON.parse(readFileSync(new URL('../dev/audit/raw-styles.json', import.meta.url), 'utf8'));

/** Raw colours and font sizes in the CSS of one file; script and template text is not styling. */
export function rawStyles(name, source) {
  const css = (name.endsWith('.vue') ? [...source.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map(m => m[1]).join('\n') : source)
    .replace(/\/\*[\s\S]*?\*\//g, '');
  const values = [...css.matchAll(/(?<![\w-])[a-z-]+\s*:\s*([^;{}]+)/g)].map(m => m[1]).join('\n');
  return {
    colors: [...values.matchAll(/#[0-9a-f]{3,8}\b|\b(?:rgb|hsl)a?\(/gi)].length,
    sizes: [...css.matchAll(/font-size\s*:\s*[\d.]+(?:px|rem|em)/g)].length,
  };
}

test('raw style detection sees declarations, not comments, selectors, tokens or scripts', () => {
  const vue = css => `<script>const a = '#fff';</script><style scoped>${css}</style>`;
  assert.deepEqual(rawStyles('a.vue', vue('a { color: #fff; box-shadow: 0 0 1px rgb(0 0 0 / 1%); font-size: 13px }')), { colors: 2, sizes: 1 });
  assert.deepEqual(rawStyles('a.vue', vue('a { color: var(--x, #abc) }')), { colors: 1, sizes: 0 });
  assert.deepEqual(rawStyles('a.vue', vue('/* #fff */ #add { color: var(--text); font-size: var(--text-sm) }')), { colors: 0, sizes: 0 });
});

test('components use the colour and size tokens', () => {
  const root = new URL('.', import.meta.url);
  const found = {};
  for (const name of readdirSync(root, { recursive: true }).map(n => n.replaceAll('\\', '/')).sort()) {
    if (!/\.(vue|css)$/.test(name) || name === 'styles.css') continue;
    const raw = rawStyles(name, readFileSync(new URL(name, root), 'utf8'));
    if (raw.colors || raw.sizes) found[name] = raw;
  }
  if (process.env.DIAL_PRINT_RAW_STYLES) console.log(JSON.stringify(found));
  assert.deepEqual(found, ALLOWED, 'use a token from styles.css, or lower the count in dev/audit/raw-styles.json if you removed one');
});

// Controls that skip the shared looks: `.btn`, `.s-link` and `.s-select` classes, or SSwitch for
// on/off. Many older ones are styled by their parent. The same rule applies: counts only shrink.
const ONE_OFFS = JSON.parse(readFileSync(new URL('../dev/audit/one-off-controls.json', import.meta.url), 'utf8'));

/** Buttons without any class, selects without `s-select` and bare checkboxes in one component. */
export function oneOffControls(source) {
  const template = source.replace(/<(script|style)\b[^>]*>[\s\S]*?<\/\1>/g, '').replace(/<!--[\s\S]*?-->/g, '');
  const tags = name => [...template.matchAll(new RegExp(`<${name}\\b((?:"[^"]*"|'[^']*'|[^>"'])*)>`, 'g'))].map(m => m[1]);
  return {
    buttons: tags('button').filter(tag => !/\s:?class="/.test(tag)).length,
    selects: tags('select').filter(tag => !/\sclass="[^"]*\bs-select\b/.test(tag)).length,
    checkboxes: tags('input').filter(tag => /\stype="checkbox"/.test(tag)).length,
  };
}

test('one-off control detection reads templates, not scripts, comments or shared controls', () => {
  assert.deepEqual(oneOffControls('<template><button @click="a > b">x</button><select v-model="y"></select><input type="checkbox"></template>'),
    { buttons: 1, selects: 1, checkboxes: 1 });
  assert.deepEqual(oneOffControls(`<script>const a = '<button>';</script><template><!-- <button> --><button class="btn" /><button :class="{ on }" />
    <select class="s-select wide" /><input type="text"></template>`), { buttons: 0, selects: 0, checkboxes: 0 });
});

test('new controls use the shared styles', () => {
  const root = new URL('.', import.meta.url);
  const found = {};
  for (const name of readdirSync(root, { recursive: true }).map(n => n.replaceAll('\\', '/')).sort()) {
    if (!name.endsWith('.vue')) continue;
    const count = oneOffControls(readFileSync(new URL(name, root), 'utf8'));
    if (Object.values(count).some(Boolean)) found[name] = count;
  }
  if (process.env.DIAL_PRINT_ONE_OFFS) console.log(JSON.stringify(found));
  assert.deepEqual(found, ONE_OFFS, 'use .btn, .s-link, .s-select or SSwitch, or lower the count in dev/audit/one-off-controls.json if you removed one');
});
