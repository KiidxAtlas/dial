import { reactive } from "vue";
import { SETUP_CANCELLED, setupApi, snapshot, type Capability, type DoctorReport } from "./bridge";
import { applySettingsChange } from "./engineTools";
import type { Entry } from './types';

/** Failure text can suggest an id, never a command. Only doctor supplies actionable recipes. */
export function setupHints(entries: readonly Entry[]): string[] {
  const ids = new Set<string>();
  for (let i = entries.length - 1; i >= Math.max(0, entries.length - 64); i--) {
    const entry = entries[i];
    if (entry.kind === 'user') break;
    const text = entry.kind === 'error' || entry.kind === 'notice' ? entry.message
      : entry.kind === 'tool' && entry.state === 'failed' ? entry.output?.text : null;
    if (!text) continue;
    const excerpt = text.slice(0, 4096);
    for (const match of excerpt.matchAll(/(?:^|[\s`'"(])(?:\/setup|dial setup)\s+([\w][\w:-]*)|\b([\w-]+)(?::| is)? (?:not installed|command not found)|command not found: ([\w-]+)/gi)) {
      const id = (match[1] || match[2] || match[3]).toLowerCase();
      ids.add(id === 'ffprobe' ? 'ffmpeg' : id);
    }
  }
  return [...ids];
}

export const capabilitySetup = reactive({
  report: null as DoctorReport | null,
  loading: false,
  error: "",
  installing: "",
  progress: "",
});

let pending: Promise<DoctorReport | null> | null = null;
/** Share detection across Settings and in-context prompts. An explicit refresh waits out older checks. */
export function checkCapabilities(refresh = false): Promise<DoctorReport | null> {
  if (pending) return refresh ? pending.then(() => checkCapabilities(true)) : pending;
  if (!refresh && capabilitySetup.report && !capabilitySetup.error) return Promise.resolve(capabilitySetup.report);
  capabilitySetup.loading = true;
  capabilitySetup.error = "";
  pending = setupApi.doctor().then((report) => capabilitySetup.report = report, (error) => {
    capabilitySetup.error = String(error);
    return null;
  }).finally(() => {
    pending = null;
    capabilitySetup.loading = false;
  });
  return pending;
}

/** What a "Manual step needed" row can offer: the page and the command its instructions name. */
export function manualStep(blocker: string): { url: string; command: string } {
  return {
    url: blocker.match(/https?:\/\/[^\s`'"<>()]+/)?.[0].replace(/[.,;:]+$/, "") ?? "",
    command: blocker.match(/\brun `([^`]+)`/i)?.[1] ?? "",
  };
}

/** Review every named plan first. This never runs an installer. */
export async function reviewCapabilities(items: readonly Capability[]): Promise<string> {
  return (await Promise.all(items.map(async (item) => {
    if (item.setupBlocker) throw new Error(item.setupBlocker);
    const plan = (await setupApi.fix(item.id, false)).trim();
    if (!plan) throw new Error(`Dial couldn't review setup for ${item.name}.`);
    return plan;
  }))).join("\n\n");
}

/** Called only after confirmation. Stop at the first failure and recheck even after partial setup. */
export async function installCapabilities(items: readonly Capability[], { reapply = false } = {}) {
  if (capabilitySetup.installing) throw new Error("Another setup is already running.");
  if (items.some((item) => item.setupBlocker)) throw new Error("This setup needs a manual step first.");
  const destination = snapshot.value;
  const workspaceRoot = destination?.workspace?.root;
  capabilitySetup.installing = items[0]?.id ?? "";
  const logs: string[] = [];
  let error = "", notice = "", cancelled = false;
  try {
    for (const [index, item] of items.entries()) {
      try {
        if (!reapply && capabilitySetup.report?.capabilities.some((row) => row.id === item.id && row.installed)) continue;
        capabilitySetup.installing = item.id;
        const label = items.length > 1 ? `${index + 1} of ${items.length} · ${item.name}` : item.name;
        capabilitySetup.progress = `Setting up ${label}…`;
        logs.push(await setupApi.fix(item.id, true, workspaceRoot, line => {
          capabilitySetup.progress = `${label} · ${line}`;
        }));
      } catch (cause) {
        cancelled = String(cause) === SETUP_CANCELLED;
        error = cancelled ? `${item.name} setup stopped.` : `Could not set up ${item.name}: ${String(cause)}`;
        break;
      }
    }
    if (logs.length && destination?.workspace && destination.connection.state === "live") {
      capabilitySetup.progress = "Applying settings…";
      const applied = await applySettingsChange({ ...destination, workspace: destination.workspace });
      if (applied === "unconfirmed") notice = "Setup was saved, but Dial couldn't confirm reloading this chat's settings.";
      if (applied === "queued") notice = "This chat will reload settings when its current turn ends.";
    }
    capabilitySetup.progress = "Checking installed capabilities…";
    const report = await checkCapabilities(true);
    if (!error && !report) error = `Setup ran, but Dial couldn't verify it: ${capabilitySetup.error}`;
    if (!error && report) {
      const unverified = items.filter((item) => !report.capabilities.some((row) =>
        row.installed && (row.id === item.id || (!row.id && row.name === item.name))));
      if (unverified.length) error = `Dial couldn't verify: ${unverified.map((item) => item.name).join(", ")}.`;
    }
    return { log: logs.join("\n\n"), error, notice, cancelled };
  } finally {
    capabilitySetup.installing = "";
    capabilitySetup.progress = "";
  }
}
