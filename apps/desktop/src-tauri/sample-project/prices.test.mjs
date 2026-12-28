import assert from 'node:assert/strict';
import { test } from 'node:test';
import { format, total } from './prices.js';

test('adds up an order', () => {
  assert.equal(total({ coffee: 2, cake: 1 }), 1125);
});

test('formats cents as dollars', () => {
  assert.equal(format(1125), '$11.25');
});

test('takes 10% off an order of exactly $20', () => {
  assert.equal(total({ coffee: 2, tea: 2, cake: 0 }), 1300);
  assert.equal(total({ coffee: 4, tea: 2 }), 1800);
});
