import { computed, ref } from "vue";
import type { DownloadEvent } from "@tauri-apps/plugin-updater";
import { formatModelBytes as bytes } from "./modelDownloadProgress.ts";
import type { Snapshot } from "./types";

/** The selected turn alone isn't enough: restarting also ends background sessions. */
export function restartBlocked(snap: Snapshot | null) {
  return !snap || snap.turnRunning || snap.sessions.some((s) => s.running);
}

type Phase = "idle" | "downloading" | "verifying" | "waiting" | "installing" | "restarting";
export type RestartDecision = { state: "busy" | "reserved" } | { state: "confirmTerminals"; ids: number[] };

/** Keep the signed download separate from the destructive step (install itself exits on Windows). */
export function createAppInstaller<T>(blocked: () => boolean, api: {
  downloadApp(update: T, progress: (event: DownloadEvent) => void): Promise<void>;
  tryReserveRestart(confirmed: number[]): Promise<RestartDecision>;
  confirmTerminals(count: number): Promise<boolean>;
  releaseRestart(): Promise<void>;
  installApp(update: T): Promise<void>;
  restartApp(): Promise<void>;
}) {
  const phase = ref<Phase>("idle");
  const error = ref("");
  const received = ref(0), total = ref(0);
  const progress = computed(() => phase.value === "downloading" && total.value > 0 && received.value <= total.value
    ? received.value / total.value : undefined);
  const installed = ref(false);
  const label = computed(() => {
    if (installed.value) return blocked() ? "Restart after turns finish" : "Retry restart";
    if (blocked()) return "Install and restart after turns finish";
    return error.value ? "Retry install and restart" : "Install and restart";
  });
  const status = computed(() => {
    switch (phase.value) {
      case "downloading": {
        const fraction = progress.value;
        if (fraction !== undefined) return `Downloading… ${Math.floor(fraction * 100)}% · ${bytes(received.value)} of ${bytes(total.value)}`;
        return received.value ? `Downloading… ${bytes(received.value)} received` : "Downloading…";
      }
      case "verifying": return "Verifying Dial Desktop update…";
      case "waiting": return "Waiting to restart: finish active turns and stop voice mode if it is on.";
      case "installing": return "Installing Dial Desktop…";
      case "restarting": return "Restarting Dial Desktop…";
      default: return error.value;
    }
  });
  let needsRelease = false;
  async function run(update: T) {
    if (phase.value !== "idle") return;
    error.value = "";
    let reserved = false;
    try {
      if (needsRelease) {
        phase.value = "waiting";
        await api.releaseRestart();
        needsRelease = false;
      }
      if (!installed.value) {
        received.value = total.value = 0;
        phase.value = "downloading";
        await api.downloadApp(update, (event) => {
          if (phase.value !== "downloading") return;
          if (event.event === "Started") {
            received.value = 0;
            total.value = event.data.contentLength ?? 0;
          } else if (event.event === "Progress") received.value += event.data.chunkLength;
          else phase.value = "verifying";
        });
      }
      phase.value = "waiting";
      let confirmed: number[] = [];
      while (!reserved) {
        const decision = await api.tryReserveRestart(confirmed);
        if (decision.state === "confirmTerminals") {
          if (!await api.confirmTerminals(decision.ids.length)) {
            phase.value = "idle";
            return;
          }
          confirmed = decision.ids;
        } else if (decision.state === "busy") {
          // Queued turns aren't necessarily in a snapshot (or associated with a session id yet).
          await new Promise(resolve => setTimeout(resolve, 500));
        } else if (decision.state === "reserved") reserved = true;
        else throw Error("Unrecognized answer to restart request");
      }
      if (!installed.value) {
        phase.value = "installing";
        await api.installApp(update);
        installed.value = true;
      }
      phase.value = "restarting";
      await api.restartApp();
    } catch (cause) {
      error.value = `Could not ${installed.value ? "restart" : "update"} Dial Desktop: ${cause}`;
      if (reserved) {
        try { await api.releaseRestart(); }
        catch (releaseError) {
          needsRelease = true;
          error.value += ` Could not unlock the session: ${releaseError}`;
        }
      }
      phase.value = "idle";
    }
  }
  return { phase, installed, error, label, status, progress, run };
}
