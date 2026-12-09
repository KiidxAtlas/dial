import test from "node:test";
import assert from "node:assert/strict";
import { buildPickerGroups, chatRoleChoices, chatRoleLabel, pickerProviders, usableModels } from "./modelPicker.ts";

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
    { provider: "anthropic", count: 1 },
    { provider: "chatgpt", count: 1 },
    { provider: "openrouter", count: 20 },
  ]);

  // Default "all" view keeps Your models, Downloaded, and compact chatgpt inline, collapsing openrouter.
  const browsing = buildPickerGroups(models, { query: "", filter: "all", isCurrent });
  assert.deepEqual(
    browsing.map((g) => ({ title: g.title, shown: g.rows.length, hidden: g.hiddenCount })),
    [
      { title: "Your models", shown: 1, hidden: 0 },
      { title: "Downloaded models", shown: 1, hidden: 0 },
      { title: "chatgpt", shown: 1, hidden: 0 },
      { title: "openrouter", shown: 0, hidden: 20 },
    ],
  );

  // Searching immediately shows matching openrouter rows without collapsing.
  const searched = buildPickerGroups(models, { query: "model-1", filter: "all", isCurrent });
  const orGroup = searched.find((g) => g.provider === "openrouter");
  assert.ok(orGroup);
  assert.equal(orGroup.hiddenCount, 0);
  assert.equal(orGroup.rows.length, 11); // model-1 and model-10..19

  // Selecting the openrouter provider filter shows all 20 rows immediately.
  const filtered = buildPickerGroups(models, { query: "", filter: "openrouter", isCurrent });
  assert.equal(filtered.length, 1);
  assert.equal(filtered[0].rows.length, 20);
  assert.equal(filtered[0].hiddenCount, 0);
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
  assert.deepEqual(groups.map(g => [g.title, g.rows, g.hiddenCount]), [
    ['Newest first', [newer, tied, older], 0], ['Date unavailable', [unknown, invalid], 0],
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
    { provider: "custom", count: 1 },
    { provider: "ollama", count: 1 },
  ]);
  assert.deepEqual(buildPickerGroups(models, options).flatMap((g) => g.rows), [apple, mlx, downloaded]);
  assert.deepEqual(buildPickerGroups(models, { ...options, query: "configured" }).flatMap((g) => g.rows), [mlx]);
  assert.deepEqual(buildPickerGroups([apple], options).flatMap((g) => g.rows), [apple]);
  assert.deepEqual(buildPickerGroups([remote], options), []);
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
  assert.deepEqual(choices.map((c) => c.group), ["Your models", "Downloaded models", "chatgpt", "claude", "openrouter", "lmstudio"]);

  // Readiness attaches only to the identical provider route, never to a same-named model elsewhere.
  const byRoute = new Map(choices.map((c) => [`${c.option.provider}/${c.option.modelId}`, c]));
  assert.equal(byRoute.get("chatgpt/gpt-6.2-astra").row, undefined);
  assert.equal(byRoute.get("openrouter/openai/gpt-6.2-astra").row, listed[0]);
  assert.equal(byRoute.get("claude/claude-opus-5-5").row, listed[1]);

  // Two routes with the same display name read differently in the closed picker.
  assert.equal(chatRoleLabel(byRoute.get("chatgpt/gpt-6.2-astra").option), "GPT-6.2 Astra · chatgpt");
  assert.equal(chatRoleLabel(byRoute.get("openrouter/openai/gpt-6.2-astra").option), "GPT-6.2 Astra · openrouter");
});
