// The main webview and Browser tabs can load the very same Vite URL. Only the former
// should talk to Desktop. Tauri installs non-writable IPC globals even in Browser tabs.
async function start() {
  const native = window.__TAURI_INTERNALS__;
  let afterMount;
  if (native?.metadata?.currentWebview?.label === 'main' && location.pathname !== '/dev/ui-preview.html') {
    window.__dialDevInternals = native;
    window.__dialDevEventInternals = window.__TAURI_EVENT_PLUGIN_INTERNALS__;
  } else {
    const { startPreview } = await import('./preview-backend.js');
    afterMount = await startPreview();
  }
  await import('/src/main.ts');
  afterMount?.();
}

start().catch(error => {
  document.getElementById('app').textContent = `Dial could not start: ${error.message ?? error}`;
  console.error(error);
});
