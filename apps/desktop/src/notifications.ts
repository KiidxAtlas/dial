import { reactive, watch } from "vue";
import { folders, notificationApi, showToast, snapshot } from "./bridge";
import { LONG_TURN_MS, notificationOffer } from "./notificationOffer";
import { ui } from "./ui";

const KEY = "dial.desktop-notifications";
const KINDS = `${KEY}.kinds`;
const OFFERED = `${KEY}.offered`;
const defaults = { approval: true, question: true, finished: true };
type NoticeKind = keyof typeof defaults;
export const notifications = reactive({ enabled: false, busy: false, error: '', kinds: { ...defaults } });

export function setNotificationKind(kind: NoticeKind, value: boolean) {
  return setNotifications(notifications.enabled, false, { ...notifications.kinds, [kind]: value });
}

export async function setNotifications(enabled: boolean, interactive = true, kinds = notifications.kinds) {
  if (notifications.busy) return;
  notifications.busy = true;
  notifications.error = "";
  try {
    await notificationApi.setEnabled(enabled, interactive, kinds);
    notifications.kinds = kinds;
    notifications.enabled = enabled;
    try {
      localStorage.setItem(KINDS, JSON.stringify(kinds));
      if (enabled) localStorage.setItem(KEY, "on");
      else localStorage.removeItem(KEY);
    } catch {
      notifications.error = "This choice could not be saved for the next launch.";
    }
  } catch (error) {
    notifications.error = String(error);
  } finally {
    notifications.busy = false;
  }
}

/**
 * Offer notifications, once, to someone who has them off: when the turn on screen has run a while,
 * or when they come back to a request that arrived while the window was in the background.
 */
function offerWhenUseful() {
  let started: number | null = null;
  let missedRequest = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const offer = () => {
    let offered = true;
    try { offered = localStorage.getItem(OFFERED) === "1"; } catch { /* Without storage the offer would repeat, so it is not made. */ }
    const message = notifications.busy ? null : notificationOffer({
      enabled: notifications.enabled, offered, missedRequest, runningMs: started === null ? null : Date.now() - started,
    });
    if (!message) return;
    try { localStorage.setItem(OFFERED, "1"); } catch { return; }
    showToast(message, {
      ms: 20_000,
      action: {
        label: "Turn on",
        run: () => void setNotifications(true).then(() =>
          showToast(notifications.error ? `Could not turn on notifications: ${notifications.error}` : "Desktop notifications enabled. Change them in Settings › Notifications.")),
      },
    });
  };
  watch(
    () => [snapshot.value?.workspace?.root, snapshot.value?.sessionId, !!snapshot.value?.turnRunning] as const,
    ([, , running]) => {
      clearTimeout(timer);
      started = running ? Date.now() : null;
      if (running) timer = setTimeout(offer, LONG_TURN_MS);
    },
    { immediate: true },
  );
  watch(
    () => (snapshot.value?.approvals?.length ?? 0) + (snapshot.value?.question ? 1 : 0),
    (now, before) => { if (now > before && !document.hasFocus()) missedRequest = true; },
  );
  window.addEventListener("focus", () => {
    if (missedRequest) offer();
    missedRequest = false;
  });
}

export async function startNotifications() {
  let opening = false;
  await notificationApi.onOpen(async ({ workspaceRoot, sessionId }) => {
    if (opening) return;
    opening = true;
    try {
      if (snapshot.value?.workspace?.root !== workspaceRoot && !(await folders.open(workspaceRoot))) return;
      if (await notificationApi.resume({ workspaceRoot, sessionId })) ui.settingsOpen = false;
    } finally {
      opening = false;
    }
  });
  try {
    const saved = JSON.parse(localStorage.getItem(KINDS) ?? '{}');
    for (const key of Object.keys(defaults) as NoticeKind[]) {
      if (typeof saved?.[key] === 'boolean') notifications.kinds[key] = saved[key];
    }
    if (localStorage.getItem(KEY) === "on") await setNotifications(true, false);
  } catch {
    showToast("Could not read the saved desktop notifications setting");
  }
  offerWhenUseful();
}
