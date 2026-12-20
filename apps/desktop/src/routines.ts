// Routines: the friendly face of clock-time schedules (`add_schedule` with `at` and `days`).
// The engine owns validation and when a saved routine runs (`list_schedules` returns `next_run`);
// this module words schedules for people and hands drafts to the editor for review.
import { watch } from "vue";
import { ui } from "./ui.ts";

let proposal: { root: string; typeId: string; prompt: string } | null = null;

// Settings loads asynchronously. Retain the draft through that mount only, not a close or redirect.
watch(() => ui.settingsOpen && ui.settingsTab === "routines", requested => {
  if (!requested) proposal = null;
}, { flush: "sync" });

/** Open Settings → Routines, never saving or replacing another open editor's draft. */
export function proposeTypeRoutine(typeId: string, prompt: string, root: string): boolean {
  if (ui.settingsOpen || !root || !typeId.trim() || !prompt.trim()) return false;
  proposal = { root, typeId, prompt: `Type ${typeId}: ${prompt.trim()}` };
  ui.settingsTab = "routines";
  ui.settingsOpen = true;
  return true;
}

export function takeTypeRoutine(root: string, live: boolean) {
  const draft = proposal;
  proposal = null;
  return live && ui.settingsOpen && draft?.root === root ? draft : null;
}

export const DAY_KEYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] as const;
export type DayKey = typeof DAY_KEYS[number];
const DAY_NAMES: Record<DayKey, string> = { mon: "Mon", tue: "Tue", wed: "Wed", thu: "Thu", fri: "Fri", sat: "Sat", sun: "Sun" };
const WEEKDAYS: DayKey[] = ["mon", "tue", "wed", "thu", "fri"];
const WEEKENDS: DayKey[] = ["sat", "sun"];
/** Canonical day list as the engine saves it: week order, and empty for every day. */
export function normalizeDays(days: readonly string[]): DayKey[] {
  const chosen = DAY_KEYS.filter(day => days.includes(day));
  return chosen.length === 7 ? [] : chosen;
}

export function daysLabel(days: readonly string[] | undefined): string {
  const set = normalizeDays(days ?? []);
  if (!set.length) return "Every day";
  if (set.join() === WEEKDAYS.join()) return "Weekdays";
  if (set.join() === WEEKENDS.join()) return "Weekends";
  return set.map(day => DAY_NAMES[day]).join(", ");
}

/** `08:00` → `8:00 AM` (or the locale's own clock style). */
export function timeLabel(hhmm: string, locale?: string): string {
  const [hour, minute] = hhmm.split(":").map(Number);
  return new Date(2000, 0, 1, hour, minute).toLocaleTimeString(locale, { hour: "numeric", minute: "2-digit" });
}

function intervalLabel(secs: number): string {
  for (const [unit, size] of [["day", 86400], ["hour", 3600], ["minute", 60]] as const) {
    if (secs % size === 0) {
      const n = secs / size;
      return n === 1 ? `Every ${unit}` : `Every ${n} ${unit}s`;
    }
  }
  return `Every ${secs} seconds`;
}

export type ScheduleEntry = {
  id: string; prompt: string; every_secs?: number | null; at?: string[]; days?: string[]; watch?: string[];
  allow?: string[]; approval?: string; paused?: boolean;
};

/** The `add_schedule` request that saves `entry` again in place with `changes` applied (edit,
 * pause or resume). Every trigger and permission it does not change is carried over unchanged. */
export function replaceRequest(entry: ScheduleEntry, changes: { prompt?: string; at?: string[]; days?: string[]; approve_all?: boolean; paused?: boolean } = {}) {
  const at = changes.at ?? entry.at ?? [];
  const days = changes.days ?? entry.days ?? [];
  const watch = entry.watch ?? [];
  const allow = entry.allow ?? [];
  return {
    id: entry.id,
    prompt: changes.prompt ?? entry.prompt,
    ...(entry.every_secs ? { every: `${entry.every_secs}` } : {}),
    ...(at.length ? { at } : {}),
    ...(at.length && days.length ? { days } : {}),
    ...(watch.length ? { watch } : {}),
    ...(allow.length ? { allow } : {}),
    ...((changes.approve_all ?? entry.approval === "auto") ? { approve_all: true } : {}),
    ...((changes.paused ?? !!entry.paused) ? { paused: true } : {}),
    replace: true,
    confirm: true as const,
  };
}

/** One line for when a saved schedule runs: "Weekdays at 8:00 AM", "Every hour", "When files change". */
export function whenLabel(entry: ScheduleEntry, locale?: string): string {
  const parts: string[] = [];
  if (entry.at?.length) parts.push(`${daysLabel(entry.days)} at ${entry.at.map(time => timeLabel(time, locale)).join(", ")}`);
  if (entry.every_secs) parts.push(intervalLabel(entry.every_secs));
  if (entry.watch?.length) parts.push(`When ${entry.watch.join(", ")} change`);
  return parts.join(" · ");
}

/** A routine's name: the first sentence of its prompt, kept short. */
export function routineTitle(prompt: string): string {
  const first = prompt.trim().split(/(?<=[.!?])\s|\n/)[0] ?? "";
  return first.length > 60 ? `${first.slice(0, 57).trimEnd()}…` : first;
}

/** The next `count` local times a draft would run after `from`, for the preview before saving. */
export function upcoming(at: readonly string[], days: readonly string[], from: Date, count = 3): Date[] {
  const allowed = normalizeDays(days);
  const out: Date[] = [];
  for (let offset = 0; offset < 15 && out.length < count; offset++) {
    const day = new Date(from.getFullYear(), from.getMonth(), from.getDate() + offset);
    const key = DAY_KEYS[(day.getDay() + 6) % 7];
    if (allowed.length && !allowed.includes(key)) continue;
    const slots = at.map(time => {
      const [hour, minute] = time.split(":").map(Number);
      return new Date(day.getFullYear(), day.getMonth(), day.getDate(), hour, minute);
    }).filter(slot => slot > from).sort((a, b) => a.getTime() - b.getTime());
    out.push(...slots.slice(0, count - out.length));
  }
  return out;
}

/** "in 5m", "in 3h", "Fri 8:00 AM", or "due now" for a time already past. */
export function nextLabel(nextSecs: number | null | undefined, nowMs = Date.now(), locale?: string): string {
  if (nextSecs == null) return "";
  const mins = Math.round((nextSecs * 1000 - nowMs) / 60000);
  if (mins <= 0) return "due now";
  if (mins < 60) return `in ${mins}m`;
  if (mins < 12 * 60) return `in ${Math.round(mins / 60)}h`;
  return new Date(nextSecs * 1000).toLocaleString(locale, { weekday: "short", hour: "numeric", minute: "2-digit" });
}

export function lastRunLabel(lastSecs: number | null | undefined, nowMs = Date.now()): string {
  if (lastSecs == null) return "Never run";
  const mins = Math.max(0, Math.round((nowMs - lastSecs * 1000) / 60000));
  if (mins < 1) return "Ran just now";
  if (mins < 60) return `Ran ${mins}m ago`;
  if (mins < 48 * 60) return `Ran ${Math.round(mins / 60)}h ago`;
  return `Ran ${Math.round(mins / 1440)}d ago`;
}
