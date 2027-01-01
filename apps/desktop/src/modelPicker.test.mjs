import test from "node:test";
import assert from "node:assert/strict";
import {
  buildPickerGroups,
  chatRoleChoices,
  defaultModelOptions,
  textChoices,
  chatRoleLabel,
  modelDefault,
  modelDefaultHint,
  sessionReasoning,
  modelKey,
  pickerProviders,
  recordRecentModel,
  toggleFavoriteSelection,
  usableModels,
} from "./modelPicker.ts";

function row(overrides) {
  return {
    provider: "anthropic",
    modelId: "claude-sonnet",
    label: "Claude Sonnet",
    contextWindow: 200000,
    reasoning: true,
    vision: true,
    configured: false,
    local: false,
    listed: false,
    catalogOnly: false,
    ...overrides,
  };
}

test('architecture blank follows main without also selecting the factory default', () => {
  const factory = { value: 'mlx-community/qwen', label: 'Qwen' };
  const blank = { value: '', label: 'Follow main model' };
  assert.deepEqual(textChoices([factory, blank], 'Default (Qwen)'), { empty: blank.label, options: [factory] });
  assert.equal(textChoices([factory], 'Default (Qwen)').empty, 'Default (Qwen)');
});

test('default model choices distinguish identical model ids on different providers', () => {
  const choices = defaultModelOptions(['chatgpt', 'openai'].map(provider => row({ provider, modelId: 'same', listed: true })));
  assert.deepEqual(choices.map(c => [c.value, c.provider, c.modelId]), [
    ['chatgpt/same', 'chatgpt', 'same'], ['openai/same', 'openai', 'same'],
  ]);
});

test('default hint requires consecutive provider-specific switches in different sessions and appears once', () => {
  const suggest = modelDefaultHint();
  const model = row({ provider: 'openai', modelId: 'same' });
  assert.equal(suggest('a', model, null), false);
  assert.equal(suggest('a', model, null), false);
  assert.equal(suggest('b', { ...model, provider: 'chatgpt' }, null), false);
  assert.equal(suggest('c', model, null), false);
  assert.equal(suggest('d', model, 'chatgpt/same'), true);
  assert.equal(suggest('e', model, null), false);
  assert.equal(modelDefaultHint()('e', model, null), false);
});

test('default hint skips existing defaults and routes without usable chat readiness', () => {
  for (const [model, saved] of [
    [row(), 'anthropic/claude-sonnet'], [row(), 'claude-sonnet'],
    [row({ catalogOnly: true }), null],
    [row({ roleReadiness: { chat: { state: 'needs_setup', reason_code: 'ambiguous_route' } } }), null],
  ]) {
    const suggest = modelDefaultHint();
    assert.equal(suggest('a', row(), null), false);
    assert.equal(suggest('b', model, saved), false);
    assert.equal(suggest('c', row(), null), false);
  }
});

test("usableModels drops disabled catalog-only providers, stale bundled rows, and account-scoped bundled IDs", () => {
  const models = [
    // Disabled provider with only static catalog rows (e.g. from older engine build)
    row({ provider: "copilot", modelId: "gpt-4o", catalogOnly: true }),
    // Account-scoped provider with stale bundled row + real listed row
    row({ provider: "chatgpt", modelId: "gpt-5-legacy", catalogOnly: true }),
    row({ provider: "chatgpt", modelId: "gpt-6", listed: true }),
    // Provider with live listing + stale bundled row
    row({ provider: "anthropic", modelId: "claude-3-haiku-20240307", catalogOnly: true }),
    row({ provider: "anthropic", modelId: "claude-sonnet-4-6", listed: true }),
    // Current unconfigured model is always preserved
    row({ provider: "chatgpt", modelId: "gemini-4-neon", catalogOnly: true }),
    // Local downloaded model is always preserved
    row({ provider: "mlx", modelId: "qwen-4bit", local: true }),
  ];

  const clean = usableModels(
    models,
    (m) => m.provider === "chatgpt" && m.modelId === "gemini-4-neon",
  );
  const ids = clean.map((m) => `${m.provider}/${m.modelId}`);
  assert.deepEqual(ids, [
    "chatgpt/gpt-6",
    "anthropic/claude-sonnet-4-6",
    "chatgpt/gemini-4-neon",
    "mlx/qwen-4bit",
  ]);
});

test("buildPickerGroups collapses large providers by default, expands on search or provider filter", () => {
  const openrouter = Array.from({ length: 20 }, (_, i) =>
    row({
      provider: "openrouter",
      modelId: `vendor/model-${i}`,
      label: `Model ${i}`,
      listed: true,
    }),
  );
  const models = [
    row({ provider: "anthropic", modelId: "claude-main", configured: true, listed: true }),
    row({ provider: "chatgpt", modelId: "gpt-6-astra", listed: true }),
    row({ provider: "mlx", modelId: "local-qwen", local: true }),
    ...openrouter,
  ];
  const isCurrent = (m) => m.provider === "anthropic" && m.modelId === "claude-main";

  // Providers exclude local-only mlx and include counts.
  assert.deepEqual(pickerProviders(models), [
    { provider: "anthropic", count: 1, hasVerifiedChat: false },
    { provider: "chatgpt", count: 1, hasVerifiedChat: false },
    { provider: "openrouter", count: 20, hasVerifiedChat: false },
  ]);

  const browsing = buildPickerGroups(models, { query: "", filter: "all", isCurrent });
  assert.deepEqual(browsing.map(g => [g.title, g.rows.map(modelKey)]), [
    ['Your models', ['anthropic/claude-main']], ['Local', ['mlx/local-qwen']], ['Discover', ['chatgpt/gpt-6-astra']],
  ]);
  assert.deepEqual(browsing[2].collapsed, [{ provider: 'openrouter', count: 20 }]);
  const expanded = buildPickerGroups(models, { query: '', filter: 'all', isCurrent, expandedProviders: new Set(['openrouter']) });
  assert.deepEqual(expanded[2].rows, [models[1], ...openrouter]);

  // Searching immediately shows matching openrouter rows without collapsing.
  const searched = buildPickerGroups(models, { query: "model-1", filter: "all", isCurrent });
  const [orGroup] = searched;
  assert.deepEqual(orGroup.collapsed, []);
  assert.equal(orGroup.rows.length, 11); // model-1 and model-10..19

  // Selecting the openrouter provider filter shows all 20 rows immediately.
  const filtered = buildPickerGroups(models, { query: "", filter: "openrouter", isCurrent });
  assert.equal(filtered.length, 1);
  assert.equal(filtered[0].rows.length, 20);
  assert.equal(filtered[0].provider, 'openrouter');
});

test("newest orders dated models across providers and keeps undated matches last", () => {
  const older = row({ modelId: 'fast-older', createdAt: 100 });
  const newer = row({ provider: 'openrouter', modelId: 'fast-newer', createdAt: 200 });
  const tied = row({ modelId: 'slow-tied', createdAt: 200 });
  const unknown = row({ provider: 'mlx', modelId: 'fast-local', local: true });
  const invalid = row({ modelId: 'fast-invalid', createdAt: -1 });
  const models = [older, unknown, newer, tied, invalid];
  const options = { query: '', filter: 'all', sort: 'newest', isCurrent: m => m === older, inlineLimit: 0 };
  const groups = buildPickerGroups(models, options);
  assert.deepEqual(groups.map(g => [g.title, g.rows]), [
    ['Newest first', [newer, tied, older]], ['Date unavailable', [unknown, invalid]],
  ]);
  const sorted = over => buildPickerGroups(models, { ...options, ...over }).flatMap(g => g.rows);
  assert.deepEqual(sorted({ query: 'fast', filter: 'anthropic' }), [older, invalid]);
  assert.deepEqual(sorted({ filter: 'on-device' }), [unknown]);
  assert.deepEqual(models, [older, unknown, newer, tied, invalid]);
});

test("one on-device filter includes Apple, MLX, and downloads without separate provider pills", () => {
  const apple = row({ provider: "apple", modelId: "foundation" });
  const mlx = row({ provider: "mlx", modelId: "configured-mlx" });
  const downloaded = row({ provider: "custom", modelId: "downloaded-gguf", local: true });
  const remote = row({ provider: "custom", modelId: "remote" });
  const ollama = row({ provider: "ollama", modelId: "ollama-model" });
  const models = [apple, mlx, downloaded, remote, ollama];
  const options = { filter: "on-device", query: "", isCurrent: () => false };

  assert.deepEqual(pickerProviders(models), [
    { provider: "custom", count: 1, hasVerifiedChat: false },
    { provider: "ollama", count: 1, hasVerifiedChat: false },
  ]);
  assert.deepEqual(buildPickerGroups(models, options).flatMap((g) => g.rows), [apple, mlx, downloaded]);
  const all = buildPickerGroups(models, { ...options, filter: 'all' });
  assert.deepEqual(all.find(g => g.title === 'Local').rows, [apple, mlx, downloaded]);
  assert.deepEqual(buildPickerGroups(models, { ...options, query: "configured" }).flatMap((g) => g.rows), [mlx]);
  assert.deepEqual(buildPickerGroups([apple], options).flatMap((g) => g.rows), [apple]);
  assert.deepEqual(buildPickerGroups([remote], options), []);
});

test('only confirmed chat readiness promotes a provider, even for mixed routes', () => {
  const ready = { roleReadiness: { chat: { state: 'ready', evidence: 'probe' } } };
  const models = [
    row({ provider: 'gemini', catalogOnly: true, ...ready }),
    row({ provider: 'mlx-serve', listed: true, roleReadiness: { chat: { state: 'unverified' } } }),
    row({ provider: 'declared', roleReadiness: { chat: { state: 'ready', evidence: 'declared' } } }),
    row({ provider: 'legacy', roleReadiness: { chat: { state: 'ready' } } }),
    row({ provider: 'exact', ...ready, row: { role_readiness: { chat: { state: 'unverified', evidence: 'probe' } } } }),
    row({ provider: 'openai', listed: true }),
    row({ provider: 'openai', modelId: 'verified', ...ready }),
  ];
  assert.deepEqual(pickerProviders(models).filter(p => p.hasVerifiedChat), [
    { provider: 'openai', count: 2, hasVerifiedChat: true },
  ]);
  const groups = buildPickerGroups(models, { query: '', filter: 'all', isCurrent: () => false });
  assert.deepEqual(groups.map(g => g.title), ['Discover']);
  assert.equal(groups[0].rows[0].modelId, 'verified');
});

test("chat role pickers offer exactly the composer picker's models and keep each route's provider", () => {
  const current = (m) => m.provider === "chatgpt" && m.modelId === "gpt-6.2-astra";
  const models = [
    row({ provider: "chatgpt", modelId: "gpt-6.2-astra", label: "GPT-6.2 Astra", configured: true }),
    row({ provider: "chatgpt", modelId: "gpt-6.2-mini", label: "GPT-6.2 Mini", listed: true }),
    row({ provider: "chatgpt", modelId: "gpt-5-legacy", catalogOnly: true }),
    row({ provider: "claude", modelId: "claude-opus-5-5", label: "Claude Opus 5.5", listed: true }),
    row({ provider: "openrouter", modelId: "openai/gpt-6.2-astra", label: "GPT-6.2 Astra", listed: true }),
    row({ provider: "lmstudio", modelId: "qwen3-coder", label: "Qwen3 Coder", listed: true }),
    row({ provider: "mlx", modelId: "/models/qwen-4bit", label: "qwen-4bit", local: true }),
    row({ provider: "copilot", modelId: "gpt-4o", catalogOnly: true }),
  ];
  // The role inventory knows only part of the list, and one route the picker does not offer.
  const listed = [
    { provider: "openrouter", model_id: "openai/gpt-6.2-astra", label: "GPT-6.2 Astra", role_readiness: { chat: { state: "ready" } } },
    { provider: "claude", model_id: "claude-opus-5-5", label: "Claude Opus 5.5", role_readiness: { chat: { state: "unverified" } } },
    { provider: "copilot", model_id: "gpt-4o", label: "GPT-4o", role_readiness: { chat: { state: "ready" } } },
  ];

  const routes = (rows) => rows.map((m) => `${m.provider}/${m.modelId}`).sort();
  const composer = buildPickerGroups(usableModels(models, current), { query: "", filter: "all", isCurrent: current, inlineLimit: Infinity })
    .flatMap((g) => g.rows);
  const choices = chatRoleChoices(models, listed, current);
  // Companion's conversation and work models (and helper roles) share this one set.
  assert.deepEqual(routes(choices.map((c) => c.option)), routes(composer));
  assert.deepEqual(routes(choices.map((c) => c.option)), [
    "chatgpt/gpt-6.2-astra", "chatgpt/gpt-6.2-mini", "claude/claude-opus-5-5",
    "lmstudio/qwen3-coder", "mlx//models/qwen-4bit", "openrouter/openai/gpt-6.2-astra",
  ]);
  assert.deepEqual(choices.map((c) => c.group), ["Your models", "Local", "Discover", "Discover", "Discover", "Discover"]);

  // Readiness attaches only to the identical provider route, never to a same-named model elsewhere.
  const byRoute = new Map(choices.map((c) => [`${c.option.provider}/${c.option.modelId}`, c]));
  assert.equal(byRoute.get("chatgpt/gpt-6.2-astra").row, undefined);
  assert.equal(byRoute.get("openrouter/openai/gpt-6.2-astra").row, listed[0]);
  assert.equal(byRoute.get("claude/claude-opus-5-5").row, listed[1]);

  // Two routes with the same display name read differently in the closed picker.
  assert.equal(chatRoleLabel(byRoute.get("chatgpt/gpt-6.2-astra").option), "GPT-6.2 Astra · ChatGPT");
  assert.equal(chatRoleLabel(byRoute.get("openrouter/openai/gpt-6.2-astra").option), "GPT-6.2 Astra · OpenRouter");
});

test("favorites and recent models sort to the top and bypass provider collapse", () => {
  const openrouter = Array.from({ length: 16 }, (_, i) =>
    row({
      provider: "openrouter",
      modelId: `vendor/model-${i}`,
      label: `Model ${i}`,
      listed: true,
      favorite: i === 5,
    }),
  );
  const currentModel = row({ provider: "anthropic", modelId: "claude-main", configured: true, listed: true });
  const favLocal = row({ provider: "mlx", modelId: "qwen-fav", local: true, favorite: true });
  const otherLocal = row({ provider: "mlx", modelId: "qwen-other", local: true });
  const recentRemote = row({ provider: "chatgpt", modelId: "gpt-recent", listed: true });
  const otherRemote = row({ provider: "chatgpt", modelId: "gpt-other", listed: true });
  const models = [currentModel, favLocal, otherLocal, recentRemote, otherRemote, ...openrouter];
  const isCurrent = (m) => m === currentModel;

  const groups = buildPickerGroups(models, {
    query: "",
    filter: "all",
    isCurrent,
    recentKeys: [modelKey(recentRemote), modelKey(favLocal), modelKey(openrouter[2])],
  });
  assert.deepEqual(
    groups.map((g) => [g.title, g.rows.map(modelKey)]),
    [
      ["Favorites", ["mlx/qwen-fav", "openrouter/vendor/model-5"]],
      ["Recent", ["chatgpt/gpt-recent", "openrouter/vendor/model-2"]],
      ["Your models", ["anthropic/claude-main"]],
      ["Local", ["mlx/qwen-other"]],
      ["Discover", ["chatgpt/gpt-other"]],
    ],
  );
  assert.deepEqual(groups.at(-1).collapsed, [{ provider: 'openrouter', count: 14 }]);

  // Favorites filter shows only favorites (both grouped and newest sort).
  const favOnly = buildPickerGroups(models, { query: "", filter: "favorites", isCurrent });
  assert.deepEqual(favOnly.map((g) => g.rows.map(modelKey)), [["mlx/qwen-fav", "openrouter/vendor/model-5"]]);

  const favNewest = buildPickerGroups(
    [
      row({ provider: "anthropic", modelId: "older", favorite: true, createdAt: 100 }),
      row({ provider: "chatgpt", modelId: "newer", favorite: true, createdAt: 300 }),
      row({ provider: "chatgpt", modelId: "non-fav", favorite: false, createdAt: 500 }),
    ],
    { query: "", filter: "favorites", sort: "newest", isCurrent: () => false },
  );
  assert.deepEqual(favNewest.map((g) => g.rows.map(modelKey)), [["chatgpt/newer", "anthropic/older"]]);

  // Filtering by a provider floats its favorites to the top.
  const orFiltered = buildPickerGroups(models, { query: "", filter: "openrouter", isCurrent });
  assert.equal(modelKey(orFiltered[0].rows[0]), "openrouter/vendor/model-5");
});

test("toggleFavoriteSelection preserves unrelated metadata and recordRecentModel deduplicates and caps", () => {
  const existing = [
    { provider: "anthropic", model: "claude-opus", thinking: "high" },
    { provider: "openai", model: "gpt-5", account_id: "acct-1" },
  ];
  const added = toggleFavoriteSelection(existing, { provider: "mlx", modelId: "qwen" }, true);
  assert.deepEqual(added, [
    ...existing,
    { provider: "mlx", model: "qwen" },
  ]);
  const removed = toggleFavoriteSelection(added, { provider: "anthropic", modelId: "claude-opus" }, false);
  assert.deepEqual(removed, [
    { provider: "openai", model: "gpt-5", account_id: "acct-1" },
    { provider: "mlx", model: "qwen" },
  ]);

  let recents = [];
  for (const k of ["a/1", "b/2", "c/3", "d/4", "e/5", "f/6", "b/2"]) {
    recents = recordRecentModel(recents, k, 5);
  }
  assert.deepEqual(recents, ["b/2", "f/6", "e/5", "d/4", "c/3"]);
});


test('new session default keeps saved scope distinct from unknown or absent settings', () => {
  for (const source of ['project', 'global', undefined]) {
    const value = 'provider/model';
    assert.deepEqual(modelDefault({ value, default: value, source }), {
      route: value, source: source === 'project' ? 'Project' : source === 'global' ? 'Global' : null,
    });
  }
  assert.deepEqual(modelDefault({ value: '' }), { route: null, source: null });
  assert.equal(modelDefault(), null);
  assert.equal(modelDefault({ value: 'private', redacted: true }), null);
});

test('reasoning distinguishes inherited, adaptive and explicit levels even when equal', () => {
  const model = { thinkingSettable: true, defaultThinking: 'medium', thinking: null };
  assert.deepEqual(sessionReasoning(model), { label: 'medium', source: 'Model default' });
  assert.deepEqual(sessionReasoning({ ...model, local: true }), { label: 'Auto', source: 'Adaptive local effort' });
  for (const local of [true, false]) {
    assert.deepEqual(sessionReasoning({ ...model, local, thinking: 'medium' }), { label: 'medium', source: 'Chat override' });
  }
  assert.equal(sessionReasoning({ ...model, thinkingSettable: false }), null);
});

test("models that need setup come last, except the current one and favorites", () => {
  const blocked = { roleReadiness: { chat: { state: "needs_setup" } } };
  const models = [
    row({ modelId: "current", configured: true, ...blocked }),
    row({ modelId: "pinned", favorite: true, ...blocked }),
    row({ modelId: "unset", configured: true, ...blocked }),
    row({ modelId: "works", listed: true }),
    row({ modelId: "unsupported", local: true, roleReadiness: { chat: { state: 'needs_setup', reason_code: 'chat_loader_unavailable' } } }),
    row({ modelId: "route", row: { role_readiness: { chat: { state: 'needs_setup', reason_code: 'chat_role_not_supported' } } } }),
    row({ modelId: "unverified", listed: true, roleReadiness: { chat: { state: 'unverified', reason_code: 'chat_probe_failed' } } }),
  ];
  const groups = buildPickerGroups(models, { query: "", filter: "all", isCurrent: (m) => m.modelId === "current" });
  assert.deepEqual(groups.map((g) => [g.title, g.rows.map((m) => m.modelId)]), [
    ["Favorites", ["pinned"]], ["Your models", ["current"]], ["Discover", ["works", "unverified"]], ["Needs setup", ["unset"]],
    ["Unavailable for chat", ["unsupported", "route"]],
  ]);
});
