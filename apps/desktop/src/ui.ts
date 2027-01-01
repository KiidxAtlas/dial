// State only the interface owns.

import { reactive, watch } from "vue";
import { devicePreference } from './devicePreference.ts';
import type { RunItem } from './toolFolds';

const INSPECTOR_TABS = ["plan", "changes", "activity", "workers", "peers", "files", "terminal", "browser", "research", "app", "boards"] as const;
export type InspectorTab = (typeof INSPECTOR_TABS)[number];
const DOCKABLE = ["files", "browser", "workers", "terminal"] as const satisfies readonly InspectorTab[];
export type DockPanel = (typeof DOCKABLE)[number];
export interface LineRange { start: number; end: number }

/** The panels' open state that survives a restart. */
export interface Layout {
  sidebarOpen: boolean;
  inspectorOpen: boolean;
  inspectorTab: InspectorTab;
  /** Stays below other panels; selecting this tab gives it the whole inspector. */
  dockedPanel: DockPanel | null;
}

/** Read a stored layout, falling back to the defaults for anything missing or malformed. */
export function parseLayout(raw: string | null): Layout {
  const layout: Layout = { sidebarOpen: true, inspectorOpen: false, inspectorTab: "plan", dockedPanel: null };
  try {
    const value = JSON.parse(raw ?? "{}");
    if (typeof value?.sidebarOpen === "boolean") layout.sidebarOpen = value.sidebarOpen;
    if (typeof value?.inspectorOpen === "boolean") layout.inspectorOpen = value.inspectorOpen;
    if (INSPECTOR_TABS.includes(value?.inspectorTab)) layout.inspectorTab = value.inspectorTab;
    if (DOCKABLE.includes(value?.dockedPanel)) layout.dockedPanel = value.dockedPanel;
    else if (value?.dockedPanel === undefined && value?.terminalDocked === true) layout.dockedPanel = "terminal";
  } catch {
    // A damaged value opens the usual layout.
  }
  return layout;
}

const preference = devicePreference('dial.layout', parseLayout);
const layout = preference.read();
const sortPreference = devicePreference<import('./modelPicker').PickerSort>('dial.modelPickerSort', raw => raw === '"newest"' ? 'newest' : 'grouped');

/** Settings pages with a Desktop entry point; `""` opens the usual first one. */
export type SettingsTab =
  | ""
  | "engine:Voice"
  | "overview"
  | "voice"
  | "keyboard"
  | "notifications"
  | "model"
  | "compaction"
  | "safety"
  | "tools"
  | "learning"
  | "companion"
  | "types"
  | "identities"
  | "storage"
  | "transfer"
  | "advanced"
  | "experimental"
  | "updates"
  | "health"
  | "maintenance"
  | "library"
  | "providers"
  | "websearch"
  | "roles"
  | "images"
  | "training"
  | "appearance"
  | "usage"
  | "skills"
  | "extensions"
  | "checks"
  | "folders"
  | "memory"
  | "schedules"
  | "routines"
  | "permissions"
  | "integrations"
  | "computer";

export const MODEL_LIBRARY_SECTIONS = ["Language models", "Image models", "Embedding models", "Decision models", "Inference engines"] as const;

export const ui = reactive({
  /** Bumped to move keyboard focus to the composer. */
  focusComposer: 0,
  sessionFilter: "",
  filePaletteQuery: '',
  transcriptJump: null as (import("./types").TranscriptHit & { root: string }) | null,
  /** Explicitly reopening the current chat should scroll even though its session key is unchanged. */
  transcriptEndRequest: null as { root: string; id: string } | null,
  activityRequest: null as { index: number } | null,
  inspectorOpen: layout.inspectorOpen,
  inspectorTab: layout.inspectorTab,
  dockedPanel: layout.dockedPanel,
  /** The side panel was put away for an empty session (not by you), so a restart keeps it open. */
  inspectorParked: false,
  /** The changed file whose diff the Changes panel shows, or `null` for the list. */
  diffPath: null as string | null,
  diffTurn: null as number | null,
  diffExpanded: false,
  /** The file open in the Files panel's viewer. */
  filePath: null as string | null,
  fileLines: null as LineRange | null,
  /** Expanded tool calls and reasoning sections, by key. */
  expanded: new Set<string>(),
  /** The composer's model picker. */
  modelPickerOpen: false,
  modelPickerFilter: 'all' as import('./modelPicker').PickerFilter,
  modelPickerSort: sortPreference.read(),
  /** The settings page replaces the conversation while open. */
  settingsOpen: false,
  /** The requested settings page, or `""` for the usual first tab. */
  settingsTab: "" as SettingsTab,
  /** The requested view of the Memory settings page, or `""` for the current one. */
  memoryView: "" as "" | "facts" | "understanding",
  modelLibrarySection: "Language models" as (typeof MODEL_LIBRARY_SECTIONS)[number],
  /** The saved type (`savedTypes`) shown in place of the transcript while open, by id. */
  typeOpen: null as string | null,
  /** With a type open: the type itself, or its own conversation. */
  typeMode: "type" as "type" | "chat",
  /** The Identity currently open in the Identity editor modal, by id. */
  identityEditorId: null as string | null,
  /** Sessions picked in the sidebar with ⌘/Ctrl- or Shift-click, by id. */
  picked: new Set<string>(),
  /** Latest session-open request, until its conversation is shown or the request ends. */
  opening: null as { id: string; root: string } | null,
  /** The session whose name is being edited, and where: the sidebar row or the title bar. */
  renaming: null as { id: string; place: "sidebar" | "title" } | null,
  /** The open context menu, at a point in the window. */
  menu: null as { x: number; y: number; items: MenuItem[]; title?: string; anchor?: HTMLElement | null; trigger?: Element } | null,
  /** The command palette (⌘K). */
  paletteOpen: false,
  filePalette: false,
  /** The keyboard shortcuts sheet (⌘/). */
  shortcutsOpen: false,
  sidebarOpen: layout.sidebarOpen,
  /** Bumped to focus the sidebar's session search (⇧⌘F). */
  focusSearch: 0,
  /** ⌘ is held down: sessions show their ⌘1–9 numbers. */
  jumpHints: false,
});

/** Settings hides the inspector without changing the user's layout. */
export function inspectorShown(): boolean {
  return ui.inspectorOpen && !ui.settingsOpen;
}

export function currentLayout(): Layout {
  return { sidebarOpen: ui.sidebarOpen, inspectorOpen: ui.inspectorOpen || ui.inspectorParked, inspectorTab: ui.inspectorTab, dockedPanel: ui.dockedPanel };
}
watch(currentLayout, preference.write);
watch(() => ui.modelPickerSort, sortPreference.write);

export type MenuItem =
  | ({
      label: string;
      icon?: string;
      /** A key hint shown on the right, like `⌘⌫`. */
      hint?: string;
      danger?: boolean;
      disabled?: boolean;
      /** A choice in a menu that switches between alternatives. */
      checked?: boolean;
      /** An alternate actions submenu opened by right-click or Shift+F10 on this item. */
      context?: { label: string; submenu: MenuItem[] };
    } & ({ run: () => void; prompt?: never; submenu?: never } | {
      prompt: { label: string; placeholder: string; maxLength: number; confirm: string; initialValue?: string; prepare?: () => void; submit: (value: string) => void };
      submenu?: never;
    } | { submenu: MenuItem[]; prompt?: never; run?: never }))
  | { divider: true };

/** Open a menu at the pointer (a right-click) or under `anchor` (a "…" button). */
export function openMenu(event: MouseEvent, items: MenuItem[], anchor?: HTMLElement | null, title?: string) {
  event.preventDefault();
  event.stopPropagation();
  const trigger = anchor ?? (event.currentTarget instanceof Element ? event.currentTarget : undefined);
  if (anchor) {
    const box = anchor.getBoundingClientRect();
    ui.menu = { x: box.left, y: box.bottom + 4, items, anchor, title, trigger };
  } else {
    ui.menu = { x: event.clientX, y: event.clientY, items, title, trigger };
  }
}

/** The transcript and Activity may display the same call without sharing its disclosure. */
export function runItemKey(session: string | null, { index, entry }: RunItem, prefix = "") {
  if (entry.kind === "tool") return prefix + entry.key;
  if (entry.kind === "received") return prefix + entryKey(session, "received", index);
  return "";
}

export function toggle(key: string) {
  if (!ui.expanded.delete(key)) ui.expanded.add(key);
}

/** Key for an entry's expanded state, scoped to its session: another session's row at the same index stays closed. */
export function entryKey(sessionId: string | null | undefined, part: string, index: number) {
  return `${sessionId ?? "new"}:${part}:${index}`;
}

export function focusComposer() {
  ui.focusComposer++;
}
