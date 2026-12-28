import assert from 'node:assert/strict';
import test from 'node:test';
import { displayModelName, friendlyModelName, modelRowName, providerName } from './modelName.ts';

test('local model paths read as the model, not the folder they live in', () => {
  const hub = '/Users/me/.cache/huggingface/hub/models--mlx-community--Qwen3-8B-4bit/snapshots/0f1e2d';
  assert.equal(displayModelName(hub), 'mlx-community/Qwen3-8B-4bit');
  assert.equal(displayModelName(`${hub}/`), 'mlx-community/Qwen3-8B-4bit');
  assert.equal(displayModelName('/h/models--unsloth--Qwen3-GGUF/snapshots/a/Qwen3-Q4_K_M.gguf'), 'unsloth/Qwen3-GGUF · Qwen3-Q4_K_M');
  assert.equal(displayModelName('/Users/me/.lmstudio/models/org/m/Llama-3-8B.Q5.GGUF'), 'Llama-3-8B.Q5');
  assert.equal(displayModelName('~/models/Mistral-7B-mlx'), 'Mistral-7B-mlx');
  assert.equal(displayModelName('C:\\Models\\phi-4\\phi-4-q4.gguf'), 'phi-4-q4');
});

test('provider model IDs are left alone', () => {
  for (const id of ['claude-sonnet-4-5', 'openai/gpt-5', 'qwen3:8b', 'models--not-a-path', '']) {
    assert.equal(displayModelName(id), id);
  }
});

test('row names prefer the label and never show a raw path', () => {
  assert.equal(modelRowName({ label: 'GPT-5', model_id: 'gpt-5' }), 'GPT-5');
  assert.equal(modelRowName({ label: '', model_id: '/x/models--a--b/snapshots/c' }), 'a/b');
  assert.equal(modelRowName({ label: '/x/y/my-model', model_id: '/x/y/my-model' }), 'my-model');
  assert.equal(modelRowName({ modelId: 'gpt-4o' }), 'gpt-4o');
});

test('bare provider IDs read as product names, and distinct releases stay distinct', () => {
  for (const [id, name] of [
    ['claude-opus-5-6', 'Claude Opus 5.6'],
    ['claude-sonnet-4', 'Claude Sonnet 4'],
    ['claude-sonnet-4-5-20250929', 'Claude Sonnet 4.5 (20250929)'],
    ['claude-sonnet-4-20250514', 'Claude Sonnet 4 (20250514)'],
    ['claude-3-5-haiku-20241022', 'Claude 3.5 Haiku (20241022)'],
    ['gpt-5.2-codex', 'GPT-5.2 Codex'],
    ['gpt-4o-mini', 'GPT-4o Mini'],
    ['gemini-2.5-pro', 'Gemini 2.5 Pro'],
  ]) assert.equal(friendlyModelName(id), name);
});

test('names that are already readable or not recognised are left alone', () => {
  for (const name of ['Claude Sonnet 4.5', 'GPT-6.2 Astra', 'gpt-4o-2024-08-06', 'claude-custom', 'qwen3:8b', 'openai/gpt-5', '']) {
    assert.equal(friendlyModelName(name), name);
  }
});

test('known providers use their own spelling and custom ones keep the name the user gave', () => {
  assert.deepEqual(['anthropic', 'openai', 'google', 'openrouter', 'my-server', 'constructor'].map(providerName),
    ['Anthropic', 'OpenAI', 'Google', 'OpenRouter', 'my-server', 'constructor']);
});
