import test from 'node:test';
import assert from 'node:assert/strict';
import {
  acceptSuggestedCommand,
  dismissSuggestedCommand,
  emptyProjectCommandPrefs,
  recordCommandUse,
  suggestedDefaultCommand,
} from './workflowPrefs.ts';

test('verification command suggestions require repeated uses, explicit opt-in, and respect dismissal', () => {
  let prefs = emptyProjectCommandPrefs();
  prefs = recordCommandUse(prefs, 'cargo test --workspace');
  prefs = recordCommandUse(prefs, 'cargo test --workspace');
  assert.equal(suggestedDefaultCommand(prefs), null);

  prefs = recordCommandUse(prefs, 'cargo test --workspace');
  assert.equal(prefs.defaultCommand, null);
  assert.equal(suggestedDefaultCommand(prefs)?.command, 'cargo test --workspace');

  const dismissed = dismissSuggestedCommand(prefs, 'cargo test --workspace');
  assert.equal(suggestedDefaultCommand(dismissed), null);

  const accepted = acceptSuggestedCommand(prefs, 'cargo test --workspace');
  assert.equal(accepted.defaultCommand, 'cargo test --workspace');
  assert.equal(suggestedDefaultCommand(accepted), null);
});
