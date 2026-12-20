import assert from 'node:assert/strict';
import test from 'node:test';
import { notificationRoute } from './notificationRoute.ts';

const here = { workspaceRoot: '/a', sessionId: 'one' };
const elsewhere = { ...here, workspaceRoot: '/b' };

test('alert clicks serialize project changes and keep only the last distinct destination', async () => {
  for (const last of [here, elsewhere, { ...here, sessionId: 'two' }]) {
    const opened = [];
    const click = notificationRoute(async target => { opened.push(target); });
    const opening = click(here);
    click({ ...here });
    click({ ...here, sessionId: 'intermediate' });
    click({ ...last });
    assert.deepEqual(opened, [here]);
    await opening;
    assert.deepEqual(opened, last === here ? [here] : [here, last]);
    await click(here);
    assert.deepEqual(opened.at(-1), here);
  }
});
