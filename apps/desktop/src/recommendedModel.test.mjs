import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { createServer } from 'vite';
import { localServers } from './providerEndpoint.ts';

const catalog = JSON.parse(readFileSync(new URL('./modelLibrary.json', import.meta.url), 'utf8'));
const GiB = 1024 ** 3;

test('the recommended model is the largest suggestion that fits, and its downloaded row is found by path', async t => {
  const server = await createServer({ configFile: false, server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { recommendedModel, downloadedRow } = await server.ssrLoadModule('/src/recommendedModel.ts');
  for (const [apple, gib, repo] of [
    [true, 48, 'Qwen/Qwen2.5-Coder-7B-Instruct-GGUF'],
    [false, 16, 'Qwen/Qwen2.5-Coder-7B-Instruct-GGUF'],
    [true, 8, 'Qwen/Qwen2.5-Coder-1.5B-Instruct-GGUF'],
    [false, 2, undefined],
    [true, null, undefined],
  ]) assert.equal(recommendedModel(catalog, apple, gib && gib * GiB)?.repo, repo, `${gib} GiB`);

  const model = recommendedModel(catalog, true, 48 * GiB);
  const at = path => ({ provider: 'mlx', local: true, modelId: path });
  const base = `/h/hub/models--Qwen--Qwen2.5-Coder-7B-Instruct-GGUF/snapshots/${model.revision}`;
  const right = at(`${base}/${model.file}`);
  const other = at(`${base}/qwen2.5-coder-7b-instruct-q8_0.gguf`);
  const stale = at(right.modelId.replace(model.revision, 'old'));
  assert.equal(downloadedRow(model, [stale, right]), right);
  assert.equal(downloadedRow({ ...model, revision: undefined }, [stale, right]), undefined);
  assert.equal(downloadedRow(model, [at(`${base}/other/${model.file}`), { ...right, local: false }]), undefined);
  assert.equal(downloadedRow({ ...model, file: null }, [right, at(base)])?.modelId, base);
  assert.equal(downloadedRow(model, [other]), undefined, 'another quantization is not the recommended file');
  assert.equal(downloadedRow(model, [other, right]), right);
  const windows = at(right.modelId.replaceAll('/', '\\'));
  assert.equal(downloadedRow(model, [windows]), windows);
});

test('local servers report what is running and what to do next', () => {
  const read = provider_status => localServers({ checked: { provider_status } });
  assert.deepEqual(read([]).map(s => [s.name, s.running]), [['Ollama', false], ['LM Studio', false]]);
  const [ollama, studio] = read([
    { id: 'ollama', state: 'reachable', models: 2, base_url: 'http://127.0.0.1:11434' },
    { id: 'lm-studio', state: 'reachable', models: 0 },
  ]);
  assert.deepEqual([ollama.running, ollama.text], [true, 'http://127.0.0.1:11434 · 2 models']);
  assert.match(studio.text, /No models yet/);
  assert.match(read([{ id: 'lm-studio', state: 'auth-required' }])[1].text, /asks for a key/);
  assert.equal(read([{ id: 'ollama', state: 'unavailable' }])[0].running, false);
});
