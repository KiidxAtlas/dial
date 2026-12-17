// The App panel's host setup: this machine's built-in hypervisor and the steps that install it.
// Host-wide, not tied to a workspace.
import { ref, shallowRef } from "vue";
import { appHostApi, appRunnerMessage, type AppHostSetup } from "./appRunner";

/** Most log lines kept per step. */
const HOST_LOG_LINES = 1000;

export function useHostSetup(pane: {
  /** A start, an import or another target's open run is in the way of changing the host. */
  locked: () => boolean;
  /** Re-read the pane's state after a step. */
  refresh: () => Promise<void>;
  importDisk: () => Promise<void>;
}) {
  const host = shallowRef<AppHostSetup | null>(null);
  const hostLoading = ref(false);
  const hostError = ref<string | null>(null);
  const hostBusy = ref<string | null>(null);
  const hostProgress = ref<Record<string, string>>({});
  /** Every progress line per step, newest last, for HostSetup's **Show log**. */
  const hostLog = ref<Record<string, string[]>>({});
  const hostCancelling = ref(false);

  async function loadHost() {
    hostLoading.value = true;
    hostError.value = null;
    try {
      host.value = await appHostApi.setup();
    } catch (e) {
      hostError.value = appRunnerMessage(e);
    } finally {
      hostLoading.value = false;
    }
  }

  async function installStep(step: string) {
    if (hostBusy.value || pane.locked()) return;
    hostBusy.value = step;
    hostError.value = null;
    hostProgress.value = { ...hostProgress.value, [step]: "" };
    hostLog.value = { ...hostLog.value, [step]: [] };
    hostCancelling.value = false;
    try {
      host.value = await appHostApi.install(step);
    } catch (e) {
      hostError.value = appRunnerMessage(e);
    } finally {
      hostBusy.value = null;
      hostCancelling.value = false;
    }
    await pane.refresh();
  }

  /** Ask the backend to stop the running install; only offered for steps it can stop. */
  async function cancelHostInstall() {
    if (!hostBusy.value || hostCancelling.value) return;
    hostCancelling.value = true;
    try {
      if (!(await appHostApi.cancel())) {
        hostCancelling.value = false;
        hostError.value = "This step cannot be cancelled from Dial; it stops when its installer finishes.";
      }
    } catch (e) {
      hostCancelling.value = false;
      hostError.value = appRunnerMessage(e);
    }
  }

  async function importHostDisk() {
    if (hostBusy.value || pane.locked()) return;
    await pane.importDisk();
    await loadHost();
  }

  function checkHost() {
    void loadHost();
    void pane.refresh();
  }

  /** A line of output from the step that is installing. */
  function recordHostProgress(event: { step: string; line: string }) {
    hostProgress.value = { ...hostProgress.value, [event.step]: event.line };
    const lines = [...(hostLog.value[event.step] ?? []), event.line].slice(-HOST_LOG_LINES);
    hostLog.value = { ...hostLog.value, [event.step]: lines };
  }

  return { host, hostLoading, hostError, hostBusy, hostProgress, hostLog, hostCancelling, loadHost, installStep, cancelHostInstall, importHostDisk, checkHost, recordHostProgress };
}
