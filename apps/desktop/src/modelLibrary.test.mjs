import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';
import { bridgeServer } from '../dev/bridge-fixture.mjs';
import vue from '@vitejs/plugin-vue';
import { createSSRApp, h } from 'vue';
import { renderToString } from 'vue/server-renderer';
import { downloadProgress } from './modelDownloadProgress.ts';
import { answerConfirmation } from '../dev/confirmation-fixture.mjs';

test('model download meter uses only measured values and keeps wire bytes separate from selection size', () => {
  const start = { running: true, expectedBytes: 1e9, percent: null, completedFiles: null, totalFiles: null, receivedBytes: null, completedBytes: null, totalBytes: null };
  for (const [update, value, max, detail] of [
    [{}, undefined, 100, /Waiting for the download helper/],
    [{ receivedBytes: 0 }, undefined, 100, /^0 B received$/],
    [{ completedBytes: 100e6, receivedBytes: 60e6 }, undefined, 100, /^100 MB processed · 60 MB received$/],
    [{ percent: 40, completedBytes: 500e6, totalBytes: 1.25e9 }, 40, 100, /^40% · 500 MB of 1.25 GB processed$/],
    [{ completedBytes: 500e6, totalBytes: 1.25e9 }, 40, 100, /^40% · 500 MB of 1.25 GB processed$/],
    [{ completedFiles: 2, totalFiles: 12, receivedBytes: 60e6 }, 2, 12, /^60 MB received · 2 of 12 files ready$/],
  ]) {
    const progress = downloadProgress({ ...start, ...update });
    assert.equal(progress.value, value);
    assert.equal(progress.max, max);
    assert.match(progress.detail, detail);
  }
  assert.equal(downloadProgress({ ...start, running: false, percent: 80, receivedBytes: 670e6 }), null);
});

test('local suggestions and default Hub format follow the native host capability', async t => {
  const server = await createServer({ configFile: false, plugins: [vue()], server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const { default: Library } = await server.ssrLoadModule('/src/components/ModelLibrary.vue');
  const { ui } = await server.ssrLoadModule('/src/ui.ts');
  const render = () => renderToString(createSSRApp({ render: () => h(Library, { preview: true }) }));
  t.after(() => { snapshot.value = null; ui.modelLibrarySection = 'Language models'; });
  for (const [platform, appleSilicon] of [['macos', true], ['macos', false], ['windows', false], ['linux', false]]) {
    // Image browsing is opt-in; language suggestions do not mix in image-generation weights.
    snapshot.value = { platform, appleSilicon };
    const html = await render();
    assert.equal(html.includes('Inkling 2 Mini IQ2_M'), appleSilicon, platform);
    assert.equal(html.includes('mlx-community/'), appleSilicon, platform);
    assert.match(html, />Image models<\/button>/);
    assert.match(html, />More<\/button>/);
    assert.doesNotMatch(html, />(?:Embedding models|Decision models|Inference engines)<\/button>/, 'expert kinds wait under More');
    assert.ok(!html.includes('embeddinggemma'));
    assert.ok(!html.includes('segmind/tiny-sd'));
    assert.match(html, /SmolLM2 1.7B Instruct/);
    assert.match(html, /<h3\b[^>]*>\s*Suggested\b.*<h3\b[^>]*>Browse Hugging Face/s, 'offline suggestions first');
    const firstDownload = html.match(/aria-label="Download ([^"]+)"/)[1];
    assert.equal(firstDownload, appleSilicon ? 'Qwen2.5 Coder 1.5B (MLX)' : 'SmolLM2 1.7B Instruct (GGUF)');
    assert.match(html, />\s*Show models\s*</); // Preview never contacts the Hub; the live library lists models on open.
    assert.equal((html.match(/<input\b/g) ?? []).length, 1, platform);
    assert.match(html, /aria-label="Search models".*<h3\b[^>]*>\s*Suggested\b/s);
    if (appleSilicon) assert.match(html, /aria-checked="true"[^>]*>MLX<\/button>/);
    else assert.doesNotMatch(html, /role="radiogroup"[^>]*aria-label="Model format"/);
  }
  ui.modelLibrarySection = 'Embedding models';
  const embeddings = await render();
  assert.match(embeddings, /aria-pressed="true"[^>]*>Embedding models<\/button>/);
  assert.match(embeddings, />Decision models<\/button>.*>Inference engines<\/button>/s);
  assert.match(embeddings, /Available embedding models/);
  assert.match(embeddings, /Suggested Ollama models/);
  assert.equal((embeddings.match(/<input\b/g) ?? []).length, 1);
  assert.match(embeddings, /disabled[^>]*aria-label="Download and use embeddinggemma"/);
  assert.doesNotMatch(embeddings, /Browse Hugging Face|SmolLM2|Choose a downloaded model for this session/);
  ui.modelLibrarySection = 'Decision models';
  const decisions = await render();
  assert.match(decisions, /aria-pressed="true"[^>]*>Decision models<\/button>/);
  assert.match(decisions, /Available decision models/);
  assert.equal((decisions.match(/<input\b/g) ?? []).length, 1);
  assert.match(decisions, /Open a project with a connected Dial engine/);
  assert.doesNotMatch(decisions, /Browse Hugging Face|embeddinggemma|Choose a downloaded model for this session/);
});

// Exercise the real bridge against fake native IPC, answering consent separately in Dial.
function fakeIpc(t, invoke) {
  const previous = globalThis.window;
  t.after(() => { if (previous === undefined) delete globalThis.window; else globalThis.window = previous; });
  globalThis.window = { __TAURI_INTERNALS__: { invoke, transformCallback: () => 1 } };
}

test('embedding setup reviews first, assigns only after consent, and applies in its originating workspace', async t => {
  const server = await bridgeServer(t, { appType: 'custom' });
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const { setupEmbeddingModel } = await server.ssrLoadModule('/src/embeddingModels.ts');
  t.after(() => { snapshot.value = null; });
  for (const [name, confirm, move] of [['decline', false], ['confirm', true], ['change workspace while pulling', true, 'workspace'], ['change chat while pulling', true, 'chat']]) {
    await t.test(name, async s => {
      const workspaceRoot = '/project';
      const expectSession = { sessionId: 'original', engineId: 1 };
      snapshot.value = { workspace: { root: workspaceRoot }, ...expectSession, connection: { state: 'live' }, turnRunning: true };
      const calls = [];
      await answerConfirmation(s, server, prompt => {
        calls.push(['confirm', prompt.message]);
        return confirm;
      });
      fakeIpc(s, async (cmd, args) => {
        calls.push([cmd, args]);
        if (cmd === 'doctor_fix') {
          if (!args.apply) return 'Review plan';
          if (move === 'workspace') snapshot.value = { ...snapshot.value, workspace: { root: '/other' } };
          if (move === 'chat') snapshot.value = { ...snapshot.value, sessionId: 'other' };
          return 'Setup finished';
        }
        if (cmd === 'apply_saved_settings') return true;
        assert.fail(cmd);
      });
      assert.equal(await setupEmbeddingModel('embeddinggemma', workspaceRoot), confirm ? 'Setup finished' : null);
      const id = 'embeddings:embeddinggemma';
      assert.deepEqual(calls[0], ['doctor_fix', { id, apply: false, workspaceRoot }]);
      assert.deepEqual(calls[1], ['confirm', 'Review plan']);
      assert.deepEqual(calls.slice(2), confirm ? [
        ['doctor_fix', { id, apply: true, workspaceRoot }],
        ...(!move ? [['apply_saved_settings', { workspaceRoot, expectSession }]] : []),
      ] : []);
    });
  }
});

test('model helper setup streams measured bytes, blocks duplicates and clears on failure for retry', async t => {
  const server = await createServer({ configFile: false, plugins: [vue()], appType: 'custom', server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { modelDownloads, modelHelper } = await server.ssrLoadModule('/src/bridge.ts');
  const { default: Library } = await server.ssrLoadModule('/src/components/ModelLibrary.vue');
  const render = () => renderToString(createSSRApp({ render: () => h(Library, { preview: false }) }));
  const previous = globalThis.isTauri;
  t.after(() => { if (previous === undefined) delete globalThis.isTauri; else globalThis.isTauri = previous; });
  globalThis.isTauri = true;
  let channel, fail;
  fakeIpc(t, async (cmd, args) => {
    assert.equal(cmd, 'model_hub_setup');
    if (channel) return true;
    channel = args.progress;
    return new Promise((_, reject) => { fail = reject; });
  });
  const run = modelDownloads.setup();
  await assert.rejects(modelDownloads.setup(), /already running/);
  const event = { phase: 'download', receivedBytes: 1024, totalBytes: 4096 };
  channel.onmessage(event);
  assert.deepEqual(modelHelper.value, event);
  const html = await render();
  assert.match(html, /<progress[^>]*value="25"/);
  assert.match(html, /aria-label="Download [^"]+" disabled/);
  channel.onmessage({ phase: 'install' });
  assert.deepEqual(modelHelper.value, { phase: 'install' });
  assert.doesNotMatch(await render(), /<progress[^>]*value=/);
  fail(new Error('disk full'));
  await assert.rejects(run, /disk full/);
  channel.onmessage(event);
  assert.equal(modelHelper.value, null);
  assert.equal(await modelDownloads.setup(), true);
});

test('missing download status preserves the active transfer until a valid response', async t => {
  const server = await bridgeServer(t, { appType: 'custom' });
  const { transfer, refreshTransfer, pollError } = await server.ssrLoadModule('/src/modelTransfer.ts');
  const running = { repo: 'org/model', running: true, completed: false };
  transfer.value = running;
  const responses = [null, { ...running, running: false, completed: true }];
  fakeIpc(t, async () => responses.shift());
  await refreshTransfer();
  assert.deepEqual(transfer.value, running);
  assert.match(pollError.value, /No download status/);
  await refreshTransfer();
  assert.equal(transfer.value.completed, true);
  assert.equal(pollError.value, '');
});

test('cancelling a shared download ends recommendation setup and ignores a late status', async t => {
  const server = await bridgeServer(t, { appType: 'custom' });
  const { transfer, refreshTransfer, cancelTransfer, transferCompleted } = await server.ssrLoadModule('/src/modelTransfer.ts');
  const running = { repo: 'org/model', running: true, completed: false };
  const cancelled = { ...running, running: false };
  const stale = Promise.withResolvers();
  let calls = 0;
  fakeIpc(t, async command => {
    if (command === 'model_download_cancel') return cancelled;
    assert.equal(command, 'model_download_status');
    return [running, stale.promise, cancelled][calls++];
  });
  await refreshTransfer();
  const completed = transferCompleted(running.repo);
  const delayed = refreshTransfer();
  await cancelTransfer();
  stale.resolve(running);
  await delayed;
  assert.equal(await completed, false);
  assert.deepEqual(transfer.value, cancelled);
});

test('library activation belongs to the completed variant and uninterrupted chat choice', async t => {
  const server = await bridgeServer(t, { appType: 'custom' });
  const { transfer } = await server.ssrLoadModule('/src/modelTransfer.ts');
  const { snapshot } = await server.ssrLoadModule('/src/bridge.ts');
  const { setUpRecommended } = await server.ssrLoadModule('/src/recommendedModel.ts');
  const model = { repo: 'org/model', name: 'Model', file: 'nested/q4.gguf' };
  const modelId = `/hub/models--org--model/snapshots/new/${model.file}`;
  const chat = { workspace: { root: '/project' }, sessionId: 'original', engineId: 1, connection: { state: 'live' } };
  const choices = [];
  let unsupported = false;
  fakeIpc(t, async (command, args) => {
    if (command === 'discover_models') {
      const roleReadiness = unsupported ? { chat: { state: 'needs_setup', reason_code: 'chat_role_not_supported' } } : undefined;
      snapshot.value = { ...chat, models: [{ modelId, provider: 'mlx', local: true, roleReadiness }] };
    } else {
      assert.equal(command, 'set_model');
      choices.push([args.modelId, args.expectSession]);
    }
    return true;
  });
  for (const scenario of ['wrong variant', 'left and returned', 'newer choice', 'unsupported', 'completed']) {
    unsupported = scenario === 'unsupported';
    snapshot.value = chat;
    await setUpRecommended(model, async () => {
      if (scenario === 'left and returned') {
        snapshot.value = { ...chat, sessionId: 'other' };
        snapshot.value = chat;
      }
      if (scenario === 'newer choice') snapshot.value = { ...chat, model: { modelId: 'other' } };
      transfer.value = { repo: model.repo, file: scenario === 'wrong variant' ? 'q8.gguf' : model.file, running: false, completed: true };
      return true;
    });
    assert.deepEqual(choices, scenario === 'completed' ? [[modelId, { sessionId: 'original', engineId: 1 }]] : [], scenario);
  }
});

test('a confirmed model selection survives helper setup, but never bypasses either consent', async t => {
  const server = await createServer({ configFile: false, appType: 'custom', server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { modelDownloads } = await server.ssrLoadModule('/src/bridge.ts');
  for (const [name, modelConsent, missing, helperConsent, starts, setups, running] of [
    ['ready', true, false, false, 1, 0, true],
    ['setup accepted', true, true, true, 2, 1, true],
    ['setup declined', true, true, false, 1, 1, false],
    ['model declined', false, true, true, 0, 0, false],
  ]) {
    await t.test(name, async s => {
      const selections = [];
      let prompts = 0, helpers = 0;
      await answerConfirmation(s, server, () => { prompts++; return modelConsent; });
      fakeIpc(s, async (cmd, args) => {
        if (cmd === 'model_hub_setup') { helpers++; return helperConsent; }
        assert.equal(cmd, 'model_download_start'); selections.push(args);
        return missing && !helpers ? null : { running: true };
      });
      const selection = { repo: 'org/model', file: 'nested/q4.gguf', expectedBytes: 5e9 };
      const result = await modelDownloads.start(selection.repo, '5 GB', selection.expectedBytes, selection.file);
      assert.equal(!!result?.running, running);
      assert.equal(prompts, 1); assert.equal(helpers, setups);
      assert.deepEqual(selections, Array(starts).fill(selection));
    });
  }
});

test('image search uses the text-to-image catalog; downloads require consent for the whole repository', async t => {
  const server = await createServer({ configFile: false, server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { modelDownloads } = await server.ssrLoadModule('/src/bridge.ts');
  const calls = [];
  await answerConfirmation(t, server, prompt => { calls.push(['confirm', prompt.message]); return true; });
  fakeIpc(t, async (cmd, args) => {
    calls.push([cmd, args]);
    if (cmd === 'model_hub_search') return [{ id: 'org/artist', pipeline_tag: 'text-to-image' }];
    if (cmd === 'model_download_start') return { running: true };
    assert.fail(cmd);
  });
  const [row] = await modelDownloads.search('artist', 'Images');
  assert.deepEqual(calls, [['model_hub_search', { query: 'artist', format: 'Images', sort: 'downloads' }]]);
  await modelDownloads.start(row.id, '4 GB', 4e9);
  assert.deepEqual(calls[1], ['confirm', 'Download org/artist (about 4 GB) from Hugging Face to this computer? This does not switch your chat model.']);
  assert.deepEqual(calls[2], ['model_download_start', { repo: row.id, file: null, expectedBytes: 4e9 }]);
});

test('file removal requires consent and only sends the selected snapshot entry to native', async t => {
  const server = await createServer({ configFile: false, appType: 'custom', server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { modelDownloads } = await server.ssrLoadModule('/src/bridge.ts');
  for (const consent of [false, true]) {
    await t.test(consent ? 'confirmed' : 'declined', async s => {
      const selected = { repo: 'org/m', revision: 'abc', file: 'nested/q4.gguf' };
      const calls = [];
      await answerConfirmation(s, server, () => consent);
      fakeIpc(s, async (cmd, args) => {
        calls.push([cmd, args]);
      });
      const removed = await modelDownloads.removeFile(selected.repo, { revision: selected.revision, path: selected.file, bytes: 42 });
      assert.equal(removed, consent);
      assert.deepEqual(calls, consent ? [['model_cache_remove_file', selected]] : []);
    });
  }
});

test('Hub rows offer the largest GGUF that fits RAM as the one-click download, and the whole repo otherwise', async t => {
  const server = await createServer({ configFile: false, server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { quant, hubDownloadOptions, isGgufWeight } = await server.ssrLoadModule('/src/hubSizes.ts');
  const GB = 1e9, ram = 16 * 1024 ** 3;
  const files = [
    { path: 'README.md', size: 1000, split: false },
    { path: 'm-Q2_K.gguf', size: 3 * GB, split: false },
    { path: 'm-Q4_K_M.gguf', size: 5 * GB, split: false },
    { path: 'm-Q8_0.gguf', size: 9 * GB, split: false },
    { path: 'mmproj-F16.gguf', size: 0.5 * GB, split: false },
    { path: 'BF16/m-BF16-00001-of-00002.gguf', size: 8 * GB, split: true },
  ];
  assert.deepEqual(['m-Q4_K_M.gguf', 'UD-IQ2_XXS/x-UD-IQ2_XXS.gguf', 'x.Q8_0.gguf', 'odd.gguf'].map(quant), ['Q4_K_M', 'IQ2_XXS', 'Q8_0', 'odd.gguf']);
  // 9 GB * 1.25 + 1.5 GiB exceeds 60% of 16 GiB; 5 GB fits.
  const options = hubDownloadOptions(files, true, ram);
  assert.deepEqual(options.pick, { bytes: 5 * GB, file: 'm-Q4_K_M.gguf', label: 'Q4_K_M · 5.00 GB' });
  assert.equal(hubDownloadOptions(files, true, null).pick.file, 'm-Q2_K.gguf', 'unknown RAM: smallest');
  assert.equal(hubDownloadOptions(files, true, 1024 ** 3).pick.file, 'm-Q2_K.gguf', 'nothing fits: smallest');
  assert.equal(options.summary, '3 files · 3.00 GB–9.00 GB');
  assert.equal(hubDownloadOptions(files, false, ram).pick.bytes, 25.5 * GB + 1000);
  assert.equal(hubDownloadOptions([{ path: 'a', size: 0, split: false }], false, ram).pick, null, 'unknown size is never offered');
  assert.equal(hubDownloadOptions([{ path: 'a-00001-of-00002.gguf', size: 5, split: true }], true, ram).summary, 'Split GGUF only · not supported');
  // Projectors pair with a weight file; the expanded quant list must not offer them as models.
  assert.deepEqual(options.quants.map(f => f.path), ['m-Q2_K.gguf', 'm-Q4_K_M.gguf', 'BF16/m-BF16-00001-of-00002.gguf', 'm-Q8_0.gguf'], 'split shards stay listed so the UI can label them');
  assert.deepEqual(['mmproj-F16.gguf', 'vision/MMPROJ-model-f16.GGUF', 'm-Q4_K_M.gguf', 'README.md'].map(isGgufWeight), [false, false, true, false]);
});

test('a missing size is reported as unknown, never as a missing file or a smaller download', async t => {
  const server = await createServer({ configFile: false, server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { hubDownloadOptions, repoTotal, weightFit } = await server.ssrLoadModule('/src/hubSizes.ts');
  const GB = 1e9, ram = 16 * 1024 ** 3;
  const file = (path, size = 0, split = false) => ({ path, size, split });
  // GGUF weights the Hub listed without a size are still files the row can open.
  const unknown = hubDownloadOptions([file('README.md', 10), file('m-Q4_K_M.gguf')], true, ram);
  assert.equal(unknown.summary, 'Size unknown');
  assert.equal(unknown.pick, null);
  assert.equal(unknown.fit, null);
  assert.equal(hubDownloadOptions([file('README.md', 10)], true, ram).summary, 'No GGUF files');
  assert.equal(hubDownloadOptions([file('m-Q2_K.gguf'), file('m-Q4_K_M.gguf', 5 * GB)], true, ram).summary, '5.00 GB', 'a sized quant is still offered');
  // A folder entry or an empty marker file does not blank the total; a weight without a size does.
  const repo = [file('unet'), file('unet/diffusion_pytorch_model.safetensors', 3 * GB), file('vae/config.json', 500), file('.gitkeep'), file('model_index.json', 500)];
  assert.equal(repoTotal(repo), 3 * GB + 1000);
  assert.deepEqual(hubDownloadOptions(repo, false, ram).pick, { bytes: 3 * GB + 1000, label: '3.00 GB' });
  assert.equal(repoTotal([...repo, file('text_encoder/model.safetensors')]), 0);
  assert.equal(hubDownloadOptions([...repo, file('text_encoder/model.safetensors')], false, ram).summary, 'Size unknown');
  assert.equal(repoTotal([file('unet'), file('.gitkeep')]), 0, 'nothing sized');
  // 5 GB * 1.25 + 1.5 GiB is 7.3 GiB; the tooltip states both figures in the unit RAM is counted in.
  assert.match(weightFit(5 * GB, ram).tip, /~7\.3 GiB resident against 16 GiB system RAM/);
});


test('a smaller choice is strictly smaller than the largest fitting GGUF and shows both costs', async t => {
  const server = await createServer({ configFile: false, server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { hubDownloadOptions } = await server.ssrLoadModule('/src/hubSizes.ts');
  const GB = 1e9, GiB = 1024 ** 3;
  const files = [
    { path: 'm-Q5_K.gguf', size: 5 * GB, split: false },
    { path: 'm-Q2_K.gguf', size: 2 * GB, split: false },
    { path: 'm-Q3_K.gguf', size: 3 * GB, split: false },
    { path: 'm-Q4_K.gguf', size: 5 * GB, split: false },
    { path: 'm-Q4_K-00001-of-00002.gguf', size: 4 * GB, split: true },
    { path: 'm-Q6_K.gguf', size: 0, split: false },
    { path: 'mmproj-m-F16.gguf', size: 4 * GB, split: false },
  ];
  const choices = (files, ram) => hubDownloadOptions(files, true, ram).quants
    .filter(f => f.choice).map(f => [f.path, f.choice, f.downloadSize, f.fit?.estimatedMemory]);
  assert.deepEqual(choices(files, 16 * GiB), [
    ['m-Q3_K.gguf', 'smaller', '3.00 GB', '~5.0 GiB'],
    ['m-Q4_K.gguf', 'largest', '5.00 GB', '~7.3 GiB'],
  ]);
  for (const ram of [null, 4 * GiB]) assert.deepEqual(choices(files, ram), [], 'no fit claim on fallback');
  assert.deepEqual(choices(files.filter(f => f.size >= 4 * GB), 16 * GiB), [
    ['m-Q4_K.gguf', 'largest', '5.00 GB', '~7.3 GiB'],
  ], 'same-size variants and smaller split shards are not offered as smaller choices');
});

test('chat model selection needs runtime setup consent and stays with the original session', async t => {
  const server = await createServer({ configFile: false, appType: 'custom', server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { useConversationModelChoice } = await server.ssrLoadModule('/src/conversationModelChoice.ts');
  const model = { provider: 'mlx', modelId: 'local-chat', label: 'Local chat', local: true,
    localEngine: { selected: 'auto', choices: ['auto'], default: 'mlx', installed: { mlx: false } } };
  for (const [name, accepted, switchAt] of [
    ['accepted', true, null], ['declined', false, null],
    ['session changes during setup', true, 'runtime_setup'], ['session changes during discovery', true, 'discover_models'],
  ]) {
    await t.test(name, async s => {
      const workspaceRoot = '/fixture/project', sessionId = 'original-chat';
      let snap = { workspace: { root: workspaceRoot }, sessionId, engineId: 1, connection: { state: 'live' } };
      const calls = [];
      fakeIpc(s, async (command, args) => {
        calls.push([command, args]);
        if (command === switchAt) snap = { ...snap, sessionId: 'different-chat' };
        if (command === 'runtime_setup') return accepted;
        if (command === 'set_model') return true;
        assert.equal(command, 'discover_models');
      });
      const ok = accepted && switchAt === null;
      const expectSession = { sessionId, engineId: 1 };
      assert.equal(await useConversationModelChoice(() => snap).choose(model), ok);
      assert.deepEqual(calls, [
        ['runtime_setup', { runtime: 'mlx' }],
        ...(accepted && switchAt !== 'runtime_setup' ? [['discover_models', { force: true, workspaceRoot, expectSession }]] : []),
        ...(ok ? [['set_model', { workspaceRoot, expectSession, provider: 'mlx', modelId: 'local-chat', inventory: false }]] : []),
      ]);
    });
  }
});

test('the picker can replace a queued model before the running turn finishes', async t => {
  const server = await bridgeServer(t, { appType: 'custom' });
  const { useConversationModelChoice } = await server.ssrLoadModule('/src/conversationModelChoice.ts');
  const snap = { workspace: { root: '/fixture' }, sessionId: 'chat', engineId: 1, connection: { state: 'live' },
    turnRunning: true, model: { provider: 'fixture', modelId: 'current' } };
  const picker = useConversationModelChoice(() => snap);
  const calls = [];
  const reply = Promise.withResolvers();
  fakeIpc(t, (command, args) => {
    assert.equal(command, 'set_model');
    calls.push(args.modelId);
    return calls.length === 1 ? reply.promise : true;
  });
  let closed = 0;
  const close = () => { closed++; };
  const first = picker.choose({ provider: 'fixture', modelId: 'next' }, close);
  const second = picker.choose(snap.model, close);
  reply.resolve(false);
  assert.deepEqual(await Promise.all([first, second]), [false, true]);
  assert.deepEqual(calls, ['next', 'current']);
  assert.equal(closed, 2);
});

test('a dispatched model pick waits for the original worker reply after navigation', async t => {
  const server = await bridgeServer(t, { appType: 'custom' });
  const { useConversationModelChoice } = await server.ssrLoadModule('/src/conversationModelChoice.ts');
  for (const confirmed of [true, false]) {
    await t.test(confirmed ? 'confirmed' : 'rejected', async s => {
      let snap = { workspace: { root: '/original' }, sessionId: 'chat', engineId: 1, connection: { state: 'live' }, turnRunning: true };
      const reply = Promise.withResolvers();
      fakeIpc(s, (command, args) => {
        assert.equal(command, 'set_model');
        assert.deepEqual(args.expectSession, { sessionId: 'chat', engineId: 1 });
        return reply.promise;
      });
      let settled = false;
      const result = useConversationModelChoice(() => snap).choose({ provider: 'fixture', modelId: 'new' }).then(ok => { settled = true; return ok; });
      snap = { ...snap, engineId: 2 };
      await Promise.resolve();
      assert.equal(settled, false);
      if (confirmed) reply.resolve(true);
      else reply.reject('The engine refused the model');
      assert.equal(await result, confirmed);
    });
  }
});

test('image model discovery refreshes the image purpose and retains cached rows if the scan fails', async t => {
  const server = await createServer({ configFile: false, appType: 'custom', server: { middlewareMode: true, ws: false }, optimizeDeps: { noDiscovery: true } });
  t.after(() => server.close());
  const { discoverImageModels } = await server.ssrLoadModule('/src/imageModelDiscovery.ts');
  const root = '/fixture/project';
  const artist = { provider: 'image-server', model_id: 'artist', label: 'Artist', image_api: null };
  const route = { ok: true, model: 'artist', role: { provider: 'image-server', model: 'artist' } };
  for (const failed of [false, true]) {
    await t.test(failed ? 'serve cached choices' : 'serve refreshed choices', async s => {
      const calls = [];
      fakeIpc(s, async (command, args) => {
        assert.equal(command, 'engine_call');
        assert.equal(args.workspaceRoot, root);
        calls.push([args.method, args.params]);
        if (args.method === 'image_settings') return route;
        if (args.params.purpose === 'image') {
          if (args.params.refresh && failed) throw new Error('Scan unavailable');
          return { models: [artist] };
        }
        return { models: [] };
      });
      const result = await discoverImageModels(root, true);
      assert.deepEqual(result.rows, [artist]);
      assert.deepEqual(result.route, route);
      assert.equal(result.warning, failed ? 'Scan unavailable' : '');
      assert.deepEqual(calls.slice(0, failed ? 2 : 1), [
        ['list_models', { inventory: true, purpose: 'image', refresh: true }],
        ...(failed ? [['list_models', { inventory: true, purpose: 'image' }]] : []),
      ]);
    });
  }
});
