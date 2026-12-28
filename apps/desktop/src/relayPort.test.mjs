import assert from 'node:assert/strict';
import { test } from 'node:test';
import { relayPort } from './integrations.ts';

test('the relay port comes from the saved address, or the default when there is none', () => {
  for (const [url, port] of [['', 9224], [null, 9224], ['http://127.0.0.1:9300', 9300], ['http://localhost:9301/', 9301]]) assert.equal(relayPort(url), port);
  for (const url of ['http://example.com:9224', 'https://127.0.0.1:9224', 'http://127.0.0.1', 'http://127.0.0.1:70000', 'http://127.0.0.1:9224/x']) assert.throws(() => relayPort(url), /not usable/);
});
