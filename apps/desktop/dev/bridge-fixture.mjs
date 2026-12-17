import { createServer } from 'vite';

// Keep each test's module state private. Closing Vite alone leaves the bridge's
// toast expiry timers running for six seconds after the last assertion.
export async function bridgeServer(t, options = {}) {
  const server = await createServer({
    configFile: false,
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, ws: false, watch: null },
    ...options,
  });
  t.after(() => server.close());
  const { dismissToast, toasts } = await server.ssrLoadModule('/src/bridge.ts');
  t.after(() => {
    for (const toast of toasts.value) dismissToast(toast.id);
  });
  return server;
}
