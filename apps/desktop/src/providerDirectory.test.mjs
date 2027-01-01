import assert from "node:assert/strict";
import test from "node:test";
import { matchProviders, providerDirectory } from "./providerDirectory.ts";

const account = (provider, name, signed_in = false) => ({ provider, name, signed_in });
const key = (id, name, key_saved = false) => ({ provider: `api-key:${id}`, name, key_saved });

test("an account and a key for one provider are one entry with both ways in", () => {
  const list = providerDirectory([account("openai", "ChatGPT subscription"), account("cursor", "Cursor")],
    [key("groq", "Groq"), key("openai", "OpenAI"), key("anthropic", "Anthropic")]);
  assert.deepEqual(list.map(e => [e.name, e.detail, e.account, e.key]), [
    ["Anthropic", "API key", undefined, "api-key:anthropic"],
    ["OpenAI", "ChatGPT subscription or API key", "openai", "api-key:openai"],
    ["Cursor", "Account", "cursor", undefined],
    ["Groq", "API key", undefined, "api-key:groq"],
  ]);
});

test("only what is still missing is offered", () => {
  const signedIn = [account("openai", "ChatGPT subscription", true)];
  assert.deepEqual(providerDirectory(signedIn, [key("openai", "OpenAI")]).map(e => [e.account, e.key]), [[undefined, "api-key:openai"]]);
  assert.deepEqual(providerDirectory(signedIn, [key("openai", "OpenAI", true)]), []);
});

test("similar names stay separate providers, and search knows product names", () => {
  const list = providerDirectory([account("xai-oauth", "xAI Grok"), account("openai", "ChatGPT subscription")], [key("xai", "xAI API"), key("openai", "OpenAI")]);
  assert.equal(list.length, 3);
  assert.deepEqual(matchProviders(list, "chatgpt").map(e => e.id), ["openai"]);
  assert.deepEqual(matchProviders(list, " XAI ").map(e => e.id).sort(), ["xai", "xai-oauth"]);
  assert.deepEqual(matchProviders(list, "nothing"), []);
});
