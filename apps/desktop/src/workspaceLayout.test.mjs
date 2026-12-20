import test from 'node:test';
import assert from 'node:assert/strict';
import { layoutName, layouts, switchLayout } from './workspaceLayout.ts';

test('Focus and restore preserve a custom tool-only layout without rewinding active work', () => {
  const view = { sidebarOpen: false, inspectorOpen: true, inspectorParked: false, inspectorTab: 'files', dockedPanel: 'terminal' };
  const restore = switchLayout(view, layouts.Focus);
  assert.equal(layoutName(view), 'Focus');
  assert.equal(view.inspectorOpen, false);
  view.inspectorTab = 'changes';
  switchLayout(view, restore);
  assert.equal(layoutName(view), 'Development');
  assert.equal(view.sidebarOpen, false);
  assert.equal(view.inspectorTab, 'changes');
  assert.equal(view.dockedPanel, 'terminal');
});

test('an explicit layout cancels a pending inspector reveal without forgetting it on restore', () => {
  for (const name of ['Chat', 'Focus']) {
    const view = { sidebarOpen: true, inspectorOpen: false, inspectorParked: true };
    assert.equal(layoutName(view), 'Development');
    const previous = switchLayout(view, layouts[name]);
    assert.equal(layoutName(view), name);
    assert.equal(view.inspectorParked, false);
    switchLayout(view, previous);
    assert.equal(view.inspectorOpen, true);
    assert.equal(view.sidebarOpen, true);
  }
});
