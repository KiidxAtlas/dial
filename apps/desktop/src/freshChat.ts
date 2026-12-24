// `/clear` and `/new`: start over without setting the work up again.
import { collabApi, engine, showToast, snapshot } from './bridge';
import { chatFolders, fileChats } from './chatFolders';
import { ask } from './confirmation';
import { sameSessionWorker } from './draftInput';
import { draftFor } from './drafts';
import { loadModes, modes, readable } from './engineTools';
import { activeIdentityId, selectIdentityForNewSession } from './identities';
import { stopTurn } from './queue';
import { changeChatFolders, snapshotSettles } from './sessionActions';
import type { OpenSnapshot } from './types';

const settleMs = 15_000;
const clearing = new Set<string>();

/** Send `prompt` once `arrived` accepts the chat on screen; otherwise leave it in that chat's box. */
async function sendWhenOpen(root: string, prompt: string, arrived: (snap: OpenSnapshot) => boolean) {
  if (!prompt) return;
  const here = () => {
    const snap = snapshot.value;
    return snap?.workspace?.root === root && arrived(snap as OpenSnapshot) ? snap as OpenSnapshot : null;
  };
  await snapshotSettles(() => !!here()?.canSend, settleMs);
  const snap = here();
  if (snap?.canSend) {
    const scope = { workspaceRoot: root, sessionId: snap.sessionId, engineId: snap.engineId, identityId: activeIdentityId(root, snap.sessionId) };
    if (await engine.send(prompt, [], scope)) return;
  } else showToast('The new chat is not ready. Your prompt was not sent.');
  // Whatever the user typed meanwhile stays; the unsent prompt goes above it.
  const draft = snap && draftFor(snap);
  if (draft) draft.text = draft.text ? `${prompt}\n${draft.text}` : prompt;
}

/** `/new [prompt]`: a separate chat with this chat's model. The current chat stays. */
export async function newChat(snap: OpenSnapshot, prompt = '') {
  const root = snap.workspace.root;
  if (!prompt) return void await engine.newSession();
  try {
    const id = await engine.createSession(root);
    await sendWhenOpen(root, prompt, now => now.sessionId === id);
  } catch (error) { showToast(readable(error)); }
}

/** `/clear [prompt]`: the same work with an empty conversation. The old chat goes to Recently
 * Deleted; its model, folders, approval mode, Plan mode, Identity and chat folder carry over. */
export async function clearChat(snap: OpenSnapshot, prompt = '') {
  const root = snap.workspace.root;
  const old = snap.sessionId;
  prompt = prompt.trim();
  if (old && old === snap.collabSessionId) {
    try { await collabApi.reset(root, 'transcript', old); }
    catch (error) { return showToast(`Could not clear the Companion transcript: ${error}`); }
    return sendWhenOpen(root, prompt, now => now.sessionId === now.collabSessionId && now.engineId !== snap.engineId);
  }
  if (!old) return newChat(snap, prompt);
  const key = JSON.stringify([root, old]);
  if (clearing.has(key)) return;
  clearing.add(key);
  try {
    if (snap.turnRunning && !await stopFirst(snap)) return;
    // The engine refuses a chat that changed meanwhile, so these describe the chat being left.
    const planMode = !!(modes.value ?? await loadModes())?.plan;
    const identity = activeIdentityId(root, old);
    const folder = chatFolders(root).find(f => f.sessions.includes(old));
    if (!sameSessionWorker(snapshot.value, snap)) return showToast('The conversation changed. Nothing was cleared.');
    let fresh = '';
    const cleared = await engine.deleteSessions([{ id: old, title: snap.title }], async () => {
      const created = engine.createSession(root, { onlyIfIdle: true, sameWork: true, planMode });
      fresh = await (identity ? selectIdentityForNewSession(root, created, identity) : created);
      return fresh;
    });
    if (!cleared) return;
    if (folder) changeChatFolders(() => fileChats(root, [fresh], folder.id));
    await sendWhenOpen(root, prompt, now => now.sessionId === fresh);
  } catch (error) {
    showToast(readable(error));
  } finally { clearing.delete(key); }
}

async function stopFirst(snap: OpenSnapshot): Promise<boolean> {
  const id = snap.sessionId;
  if (!await ask('Dial is still working here. Stop it, move this chat to Recently Deleted and start fresh? Files it already changed stay as they are.',
    { title: 'Stop and clear?', okLabel: 'Stop and clear', kind: 'warning' })) return false;
  const here = () => sameSessionWorker(snapshot.value, snap);
  const idle = () => !snapshot.value?.turnRunning && !snapshot.value?.sessions.some(s => s.id === id && (s.running || s.waiting));
  if (here() && !idle()) {
    void stopTurn(snapshot.value as OpenSnapshot);
    await snapshotSettles(() => !here() || idle(), settleMs);
  }
  if (here() && idle()) return true;
  showToast(here() ? 'Dial did not stop in time. Nothing was cleared.' : 'The conversation changed. Nothing was cleared.');
  return false;
}
