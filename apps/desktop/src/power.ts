import { invoke, isTauri } from '@tauri-apps/api/core';
import { ref } from 'vue';

const CHECK_MS = 60_000;
/** The computer is known to be running on battery. Unknown counts as mains power. */
export const onBattery = ref(false);

/** Follow the power source while the window is visible. Returns the function that stops. */
export function watchPower(): () => void {
  if (!isTauri()) return () => {};
  let stopped = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let ticket = 0;
  async function check() {
    clearTimeout(timer);
    const mine = ++ticket;
    if (stopped || document.hidden) return;
    const battery = await invoke<boolean | null>('on_battery').catch(() => null);
    if (stopped || mine !== ticket) return;
    onBattery.value = battery === true;
    timer = setTimeout(check, CHECK_MS);
  }
  document.addEventListener('visibilitychange', check);
  void check();
  return () => {
    stopped = true;
    clearTimeout(timer);
    document.removeEventListener('visibilitychange', check);
  };
}
