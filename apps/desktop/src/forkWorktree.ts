import { folders, showToast, snapshot } from './bridge';
import { ask } from './confirmation';
import { sameSessionWorker } from './draftInput';
import { engineCall, readable } from './engineTools';
import type { OpenSnapshot } from './types';

interface WorktreeFork {
  workspace_root: string;
  branch: string;
  session_id: string;
  forked_from: string;
}

let creating = false;

/** Creation and opening are separate decisions. Never switch the source session. */
export async function forkWorktree(snap: OpenSnapshot) {
  const { sessionId, engineId, workspace: { root } } = snap;
  const ready = () => sameSessionWorker(snapshot.value, snap) && !snapshot.value.turnRunning &&
    !snapshot.value.historyLoading && snapshot.value.connection.state === 'live';
  if (creating || !sessionId || !ready()) return;
  creating = true;
  try {
    if (!await ask(`Copy this conversation into a new Git branch and folder next to ${root}? Files start at the latest commit (HEAD), not a conversation checkpoint. Uncommitted changes and untracked files stay here. The two folders share Git history.`,
      { title: 'Explore in a new worktree?', okLabel: 'Create worktree' })) return;
    if (!ready()) return showToast('The conversation changed. No worktree created.');
    const copy = await engineCall<WorktreeFork>('fork_worktree', {
      workspace_root: root, session_id: sessionId, confirm: true,
    }, root, { sessionId, engineId });
    if (!copy?.workspace_root || copy.forked_from !== sessionId || !copy.session_id || !copy.branch) {
      return showToast('Could not verify the new checkout. Check Worktrees before trying again.');
    }
    const receipt = `Created ${copy.branch} at ${copy.workspace_root}.`;
    if (!ready()) return showToast(receipt);
    if (await ask(`${receipt} Open the project in a new window?`,
      { title: 'Conversation copied', okLabel: 'Open project', cancelLabel: 'Stay here' })) {
      if (!ready()) return showToast(receipt);
      await folders.openInWindow(copy.workspace_root);
    }
  } catch (error) {
    showToast(`Worktree fork: ${readable(error)}`);
  } finally {
    creating = false;
  }
}
