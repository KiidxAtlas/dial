import { onScopeDispose, ref } from 'vue';

// The picker grant and MediaStream belong to one webview. Share only control
// state, never pixels, chat identifiers or authority to start capture.
export function useLiveLease(surface: 'Companion' | 'Chat', stop: () => void) {
  const name = 'dial-live-capture';
  const channel = typeof BroadcastChannel === 'function' ? new BroadcastChannel(name) : null;
  const remote = ref<{ surface: string; id: string }>();
  let owner: string | undefined;
  let unlock: (() => void) | undefined;
  let request = 0;
  const announce = () => { if (owner) channel?.postMessage({ type: 'active', surface, id: owner }); };
  if (channel) {
    channel.onmessage = ({ data }) => {
      if (data?.type === 'query') announce();
      if (typeof data?.id !== 'string') return;
      if (data.type === 'active' && ['Companion', 'Chat'].includes(data.surface)) remote.value = { surface: data.surface, id: data.id };
      if (data.type === 'end' && remote.value?.id === data.id) remote.value = undefined;
      if (data.type === 'stop' && data.id === owner) stop();
    };
    channel.postMessage({ type: 'query' });
  }
  function release() {
    request++;
    if (owner) channel?.postMessage({ type: 'end', id: owner });
    owner = undefined;
    unlock?.();
    unlock = undefined;
  }
  async function acquire() {
    if (!navigator.locks || !channel) throw new Error('This webview cannot coordinate Live sharing across windows.');
    const ticket = ++request;
    return new Promise<void>((resolve, reject) => {
      void navigator.locks.request(name, { ifAvailable: true }, async lock => {
        if (!lock) throw new Error('Stop Live in the other window first.');
        if (ticket !== request) throw new Error('Sharing stopped.');
        remote.value = undefined;
        owner = crypto.randomUUID();
        announce();
        await new Promise<void>(done => { unlock = done; resolve(); });
      }).catch(reject);
    });
  }
  function stopRemote() {
    if (!remote.value) return;
    channel?.postMessage({ type: 'stop', id: remote.value.id });
    // A crashed window releases its lock without publishing an end event.
    const id = remote.value.id;
    void navigator.locks?.query().then(state => {
      if (remote.value?.id === id && !state.held?.some(lock => lock.name === name)) remote.value = undefined;
    });
  }
  const leave = () => { if (owner) stop(); release(); };
  window.addEventListener('pagehide', leave);
  onScopeDispose(() => { window.removeEventListener('pagehide', leave); release(); channel?.close(); });
  return { remote, acquire, release, stopRemote };
}
