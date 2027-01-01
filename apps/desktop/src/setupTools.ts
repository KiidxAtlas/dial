// Connectors, skills and the default model while no project is open. A small engine process
// answers and saves for every project. It starts on the first call and is shared by the pages that
// need it; a running install keeps it alive after its page closes.
import { ref } from "vue";
import { providerApi } from "./bridge";
import { engineTooOld } from "./integrations";

export const NEEDS_NEWER_ENGINE = "This version of the Dial engine needs an open project for this. Open a project, or update the engine in Settings → Updates.";
const IDLE_MS = 10_000;

/** The running install's phase, like `extensionProgress` in an open project's snapshot. */
export const toolsProgress = ref<{ revision: number; phase: string } | null>(null);

interface Connection { id: Promise<number>; failure: string }
let connection: Connection | null = null;
let calls = 0;
let idle: ReturnType<typeof setTimeout> | undefined;

function drop(which: Connection) {
  if (connection === which) connection = null;
  void which.id.then(providerApi.close).catch(() => {});
}
function connect(): Connection {
  const made: Connection = { id: Promise.resolve(0), failure: "" };
  made.id = providerApi.openTools(event => {
    if (event.event === "extension_progress") toolsProgress.value = { revision: (toolsProgress.value?.revision ?? 0) + 1, phase: event.phase };
    if (event.event === "failed") { made.failure = event.message; drop(made); }
  });
  return made;
}

export async function toolsCall<T = Record<string, unknown>>(method: string, params: Record<string, unknown> = {}): Promise<T> {
  clearTimeout(idle);
  calls++;
  const mine = connection ??= connect();
  try {
    return await providerApi.tools<T>(await mine.id, method, params);
  } catch (error) {
    // Why the process could not start arrives as an event, just after the call it failed.
    if (/disconnect|has closed|not running|no longer|worker/i.test(String(error)) && !mine.failure) await new Promise(done => setTimeout(done, 300));
    const cause = mine.failure || error;
    if (mine.failure) drop(mine);
    throw engineTooOld(cause) ? new Error(NEEDS_NEWER_ENGINE) : cause;
  } finally {
    if (!--calls) idle = setTimeout(() => { if (connection) drop(connection); }, IDLE_MS);
  }
}
