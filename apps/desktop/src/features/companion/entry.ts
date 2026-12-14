// Vite's prebundled Tauri SDK reads these aliases in development. Set them before importing it.
if (import.meta.env.DEV) {
  const dev = window as Window & { __dialDevInternals?: unknown; __dialDevEventInternals?: unknown };
  // Computed from a string variable so Vite does not rewrite the native access to the alias itself.
  const native = Reflect.get(window, '__TAURI_INTERNALS__');
  dev.__dialDevInternals = native;
  dev.__dialDevEventInternals = Reflect.get(window, '__TAURI_EVENT_PLUGIN_INTERNALS__');
}
if (location.pathname === "/island.html") void import("./island");
else void import("./start");
