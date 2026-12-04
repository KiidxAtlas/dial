import assert from 'node:assert/strict';
import test from 'node:test';
import { displayModelName, modelRowName } from './modelName.ts';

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
