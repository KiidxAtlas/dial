import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue';
import { appRunnerApi, appRunnerMessage, type AppRunInfo, type LiveGuestFrame } from '../../appRunner';
import type { OpenSnapshot } from '../../types';
import { draftPoint, parseLivePoint } from './livePoint';

/** A frame is never an action. Only an accepted typed request against that
 * frame can offer a review, and only confirmation spends the native token. */
export function useLiveGuest(snapshot: () => OpenSnapshot, notify: (message: string) => void) {
  const run = shallowRef<AppRunInfo>();
  const shot = shallowRef<LiveGuestFrame>();
  const request = shallowRef<{ start: number; text: string; frame: LiveGuestFrame; finished: boolean }>();
  const clicking = ref(false);
  let revision = 0;
  let expiry: number | undefined;
  function reset() {
    ++revision;
    window.clearTimeout(expiry);
    request.value = undefined;
    shot.value = undefined;
    run.value = undefined;
  }
  onScopeDispose(reset);

  async function capture() {
    const mine = ++revision;
    request.value = undefined;
    shot.value = undefined;
    window.clearTimeout(expiry);
    const root = snapshot().workspace.root;
    try {
      if (!run.value) {
        let state = await appRunnerApi.state(root, 'default');
        if (mine !== revision) throw new Error('Share ended.');
        if (state.openGuestTarget) state = await appRunnerApi.state(root, state.openGuestTarget);
        if (mine !== revision) throw new Error('Share ended.');
        if (!state.run || state.run.status !== 'running' || state.run.workspaceRoot !== root) throw new Error('Start a guest in the App panel first.');
        if (state.run.controller !== 'agent') throw new Error('Enable Agent access in the App panel first.');
        run.value = state.run;
      }
      const frame = await appRunnerApi.liveFrame(root, run.value.runId);
      if (mine !== revision || !frame.token || !frame.width || !frame.height) throw new Error('Guest frame unavailable.');
      shot.value = frame;
      expiry = window.setTimeout(() => { request.value = undefined; shot.value = undefined; }, 120_000);
      return frame.image;
    } catch (error) { throw new Error(appRunnerMessage(error)); }
  }

  async function submit(text: string, send: () => Promise<boolean>) {
    const frame = shot.value;
    const start = snapshot().entries.length;
    if (!frame || clicking.value || snapshot().turnRunning) return false;
    const accepted = await send();
    if (accepted && frame === shot.value) request.value = { start, text, frame, finished: false };
    return accepted;
  }

  const rows = computed(() => request.value
    ? snapshot().entries.slice(request.value.start).filter(row => row.kind !== 'notice') : []);
  // Retire permanently on abandonment, replacement or another turn, including
  // retries which reuse the same user row. Never revive an earlier offer.
  watch([rows, () => snapshot().turnRunning], ([entries, running], [, wasRunning]) => {
    const sent = request.value;
    if (!sent) return;
    const [user, answer] = entries;
    if (entries.length > 2 || (user && (user.kind !== 'user' || user.text !== sent.text || !user.images))
      || (answer && (answer.kind !== 'assistant' || answer.abandoned)) || (sent.finished && running)) {
      request.value = undefined;
    } else if (!running && (wasRunning || answer)) {
      sent.finished = true;
      if (!answer) request.value = undefined;
    }
  }, { flush: 'sync' });

  const target = computed(() => {
    const sent = request.value;
    const answer = rows.value[1];
    const { turnRunning } = snapshot();
    if (!sent || !run.value || answer?.kind !== 'assistant' || answer.abandoned || !!answer.streaming !== turnRunning) return;
    const point = parseLivePoint(turnRunning ? draftPoint(answer.text) : answer.text);
    if (!point) return;
    const { width, height } = sent.frame;
    const x = Math.min(width - 1, Math.floor(point.x * width / 1000));
    const y = Math.min(height - 1, Math.floor(point.y * height / 1000));
    return { x, y, draft: turnRunning, frame: sent.frame, run: run.value };
  });

  async function approve(review: NonNullable<typeof target.value>) {
    const current = target.value;
    if (document.hidden || !current || current.frame !== review.frame || current.x !== review.x || current.y !== review.y || current.draft !== review.draft) return;
    request.value = undefined;
    clicking.value = true;
    try {
      await appRunnerApi.liveClick(current.run.workspaceRoot, current.run.runId, current.frame, current.x, current.y);
      notify('Guest click sent. Check the result in App before continuing.');
    } catch (error) { notify(`${appRunnerMessage(error)} Check App before trying again.`); }
    finally { clicking.value = false; }
  }
  return { capture, submit, reset, target, approve, clicking, run };
}
