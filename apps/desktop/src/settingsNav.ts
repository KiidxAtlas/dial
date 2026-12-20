// How Settings is organised: four groups (General, Models, Agent, System), each with a short list
// of entries. Related pages share one entry and show as tabs at the top of it (Features holds
// feature settings from Companion to virtual machines), so the menu stays short while every
// page keeps its id for links. The engine's settings are filed onto these pages by tab, section
// and key, so a page can show the app's own controls and the engine's side by side.
// Pure, so it can be tested without the app.

export type NavGroupId = "general" | "models" | "agent" | "system";

export const NAV_GROUPS: { id: NavGroupId; title: string }[] = [
  { id: "general", title: "General" },
  { id: "models", title: "Models" },
  { id: "agent", title: "Agent" },
  { id: "system", title: "System" },
];

export interface NavPage {
  id: string;
  label: string;
  /** Compact sidebar text. Keep the full name for headings, search and assistive technology. */
  shortLabel?: string;
  /** An `Icon` name. */
  icon: string;
  group: NavGroupId;
  /** One sentence under the title; also searched. */
  about: string;
  /** Extra words search should find this page by. */
  words?: string;
  /** Works without an open project. */
  noProject?: boolean;
  /** Only engine settings: listed once a project is open, hidden when the engine has none for it. */
  engineOnly?: boolean;
  /** Heading over the engine's settings when they follow the page's own controls. */
  engineTitle?: string;
  /** The menu entry this page is a tab of; it is not listed in the menu itself. */
  parent?: string;
  /** A menu entry with no page of its own: it opens its first tab. */
  hub?: boolean;
}

/** A menu entry and the pages it shows as tabs, in order (itself first unless it is a hub). */
export type NavEntry = NavPage & { members: NavPage[] };

export const PAGES: NavPage[] = [
  // General
  { id: "overview", label: "Overview", icon: "gear", group: "general", noProject: true, about: "The settings most people change, in one place.", words: "essentials common quick ask about this chat status waiting context recent settings history changes undo restart" },
  { id: "appearance", label: "Appearance", icon: "sun", group: "general", noProject: true, engineTitle: "Display & terminal", about: "Theme, zoom, what answers draw, the background behind sessions, and how the terminal looks.", words: "theme dark light system zoom in out size background image wallpaper dim companion rainy day cafe café interactive cards diagrams charts mermaid calculator answers terminal symbols composer status line display motion economy mode performance battery autoplay" },
  { id: "notifications", label: "Notifications", icon: "bell", group: "general", parent: "appearance", noProject: true, engineTitle: "Terminal notifications", about: "Alerts while Dial works in the background.", words: "alert notify desktop notifications sound finished needs you bell" },
  { id: "keyboard", label: "Keyboard & input", shortLabel: "Keyboard", icon: "keyboard", group: "general", parent: "appearance", engineOnly: true, about: "Shortcuts, the mouse, and what Enter does while Dial works.", words: "keys shortcuts keybindings mouse enter terminal input" },
  { id: "updates", label: "Updates", icon: "download", group: "general", noProject: true, about: "Update the app, engine and installed runtimes, or choose which engine Desktop runs.", words: "version upgrade install check runtime engine path binary dial_bin diagnostics warnings shell environment browser tools reconnect desktop copy" },
  { id: "features", label: "Features", icon: "sparkle", group: "general", hub: true, noProject: true, about: "Configure optional features and open their panels.", words: "sidebar optional" },
  { id: "companion", label: "Companion", icon: "chat", group: "general", parent: "features", noProject: true, about: "Choose the models Companion uses and open its project memory.", words: "sidebar conversation model work model task workers memory" },
  { id: "voice", label: "Voice", icon: "mic", group: "general", parent: "features", noProject: true, about: "Microphone, speech volume, read-aloud, dictation, live voice and the wake word.", words: "speech tts stt read aloud dictation whisper piper kokoro say live voice wake word hey dial microphone mic input source device volume loud quiet speaker barge talk over instructions" },
  { id: "types", label: "Types", icon: "folder", group: "general", parent: "features", noProject: true, about: "Choose a model for new Type chats, where Types are saved, and whether they appear in the sidebar.", words: "type default conversation model collection save project folder global location storage" },
  { id: "identities", label: "Identities", icon: "identity", group: "general", parent: "features", noProject: true, about: "See every Identity, including ones shown only in other projects, and choose whether Identities appear in the sidebar.", words: "persona project scope all projects only this project" },
  { id: "routines", label: "Routines", icon: "sun", group: "general", parent: "features", noProject: true, about: "Things Dial does for this project at set times. Turn routines on or off, and see, edit or switch off each one.", words: "schedule scheduled daily morning briefing time clock cron recurring automation pause resume" },
  { id: "schedules", label: "Schedules", icon: "refresh", group: "general", parent: "features", about: "Every saved schedule, including timers and file watches, and whether they keep running after Dial quits.", words: "cron timer watch background service launchd systemd" },
  { id: "boards", label: "Serial boards", icon: "chip", group: "general", parent: "features", noProject: true, about: "Choose a serial device, set the baud rate and monitor its output in Boards.", words: "USB Arduino ESP32 hardware port console" },
  { id: "vm", label: "Virtual machines", icon: "monitor", group: "general", parent: "features", noProject: true, about: "Choose a registered VirtualBox or VMware machine in the App panel.", words: "VM guest console hypervisor" },
  // Models
  { id: "providers", label: "Providers & accounts", shortLabel: "Providers", icon: "globe", group: "models", noProject: true, about: "Sign in to a model provider or configure an API key.", words: "models login sign in out account authentication credentials api key token subscription hosted setup anthropic openai" },
  { id: "library", label: "Local models", shortLabel: "Local", icon: "download", group: "models", noProject: true, about: "Discover, download and select chat, image, embedding, and decision models that run on this computer.", words: "model library models download language chat image generation diffusion embedding embeddings semantic memory decision judge laya typesafe ollama hugging face local delete mlx gguf cache" },
  { id: "training", label: "LoRA training", shortLabel: "Training", icon: "activity", group: "models", parent: "library", about: "Train a local adapter from approved examples, then test it against the base model.", words: "models fine tune finetune dataset learn lora mlx gguf adapter training" },
  { id: "roles", label: "Roles & presets", shortLabel: "Roles", icon: "list", group: "models", about: "Which model handles which job, and saved setups to switch between.", words: "models role preset profile chat image embedding decision judge laya thinking helper model" },
  { id: "usage", label: "Usage & stats", shortLabel: "Usage", icon: "activity", group: "models", noProject: true, about: "Plan limits, tokens and cost.", words: "this project subscription rate limits spending" },
  { id: "model-settings", label: "Model settings", shortLabel: "Settings", icon: "brain", group: "models", hub: true, about: "How models reason, when history is compacted, and how images are made.", words: "model behavior" },
  { id: "model", label: "Model behavior", shortLabel: "Behavior", icon: "brain", group: "models", parent: "model-settings", engineOnly: true, about: "Which model answers, how it reasons, and how much it reads and writes.", words: "context requests sampling temperature reasoning thinking cache warming project understanding" },
  { id: "compaction", label: "Compaction", icon: "compress", group: "models", parent: "model-settings", engineOnly: true, about: "Choose when Dial reduces the history sent to the model and what it keeps.", words: "context history summary threshold trigger tokens percent" },
  { id: "images", label: "Image generation", shortLabel: "Images", icon: "image", group: "models", parent: "model-settings", about: "Which model makes images, and how it renders them.", words: "models image picture flux diffusion steps seed lora strength size quality moderation edit background mlx serve stable" },
  // Agent
  { id: "skills", label: "Skills", icon: "book", group: "agent", about: "Reusable procedures for bigger tasks." },
  { id: "extensions", label: "Connectors", icon: "chip", group: "agent", about: "Connect apps through MCP and manage other extensions.", words: "extensions mcp servers plugins mail email calendar" },
  { id: "tools", label: "Tools", icon: "terminal", group: "agent", engineOnly: true, about: "The tools Dial uses: shell, browser, search, language servers and more.", words: "shell browser web search lsp language servers editing verification subagents worktree plan mode commit screen replay" },
  { id: "safety", label: "Safety & permissions", shortLabel: "Permissions", icon: "shield", group: "agent", parent: "tools", engineTitle: "Approvals, sandbox & secrets", about: "When Dial asks first, what the sandbox allows, what it may never do, and folders outside the project it may use.", words: "approval ask sandbox strict dev secrets permissions allow deny rules extra folders directories portable isolation" },
  { id: "checks", label: "Checks", icon: "check", group: "agent", parent: "tools", about: "Commands run after Dial edits files.", words: "lint test verify" },
  { id: "memory", label: "Memory", icon: "pin", group: "agent", engineTitle: "Memory settings", about: "Facts Dial remembers for this project and for you, and how it remembers them.", words: "facts remember semantic rollout hindsight decision memory" },
  { id: "learning", label: "Learning", icon: "sparkle", group: "agent", parent: "memory", engineOnly: true, about: "How Dial improves from your sessions over time.", words: "agent improvement adaptive policy laya training escalation steering weights" },
  // System
  { id: "integrations", label: "Connections", icon: "link", group: "system", engineTitle: "Connection settings", about: "Hooks, SSH hosts, model profiles, computer use, the collaboration relay, MCP and provider endpoints.", words: "integrations hooks hook lifecycle pre tool use event script ssh remote host server machine key user port profile model profiles computer use screen mouse keyboard relay collaboration collab room mcp endpoint" },
  { id: "health", label: "Health & setup", shortLabel: "Health", icon: "activity", group: "system", noProject: true, about: "What Dial can use on this computer, what is missing, and how to fix it.", words: "doctor setup install capability language server lsp voice kokoro read aloud whisper piper ollama llama mlx runtime path terminal command cli fix missing check" },
  { id: "storage", label: "Storage & processes", shortLabel: "Storage", icon: "files", group: "system", noProject: true, about: "What Dial keeps and runs on this computer, and safe cleanups.", words: "storage disk space gc garbage clean cleanup cache images purge archive processes ps running stop kill memory local model server rules stream" },
  { id: "transfer", label: "Import & export", icon: "copy", group: "system", about: "Copy your settings to another computer, or bring them in from one.", words: "system backup restore export import transfer share" },
  { id: "advanced", label: "Advanced", icon: "gear", group: "system", engineOnly: true, about: "Rarely changed engine settings.", words: "system runtime local worker" },
  { id: "experimental", label: "Experimental", icon: "chip", group: "system", engineOnly: true, about: "Features still being tried out. They may change or go away.", words: "system" },
];

const BY_ID = new Map(PAGES.map((p) => [p.id, p]));

/** A page by id. Engine tabs this list does not know get a page of their own (`engine:<tab>`). */
export function pageInfo(id: string): NavPage | null {
  const known = BY_ID.get(id);
  if (known) return known;
  if (!id.startsWith("engine:")) return null;
  return { id, label: id.slice(7), icon: "gear", group: "system", engineOnly: true, about: "", words: "system" };
}

/** Engine tab → page. The Appearance tab is split further in `pageOfSetting`. */
const TAB_PAGE: Record<string, string> = {
  Common: "overview",
  Appearance: "appearance",
  Keys: "keyboard",
  Model: "model",
  Compaction: "compaction",
  Connections: "integrations",
  Safety: "safety",
  Tools: "tools",
  Memory: "memory",
  Learning: "learning",
  Advanced: "advanced",
  Experimental: "experimental",
};
const VOICE_SECTIONS = ["Read-aloud", "Dictation", "Live voice"];

/** The page an engine setting is shown on. */
export function pageOfSetting(s: { tab: string; section?: string; key: string }): string {
  if (s.tab === "Common") return "overview";
  if (s.key === "sandbox.serial_ports") return "boards";
  if (s.key.startsWith("voice.") || VOICE_SECTIONS.includes(s.section ?? "")) return "voice";
  if (s.tab === "Appearance" && s.section === "Notifications") return "notifications";
  return Object.hasOwn(TAB_PAGE, s.tab) ? TAB_PAGE[s.tab] : `engine:${s.tab}`;
}

/** Old page ids (links, palette entries, slash commands) → the page that now holds them. */
const ALIASES: Record<string, string> = {
  "": "overview",
  background: "appearance",
  maintenance: "storage",
  permissions: "safety",
  folders: "safety",
  "engine:Voice": "voice",
};

/** The page to show for a requested id, following old names. */
export function resolvePage(id: string): string {
  if (Object.hasOwn(ALIASES, id)) return ALIASES[id];
  if (id.startsWith("engine:")) {
    const tab = id.slice(7);
    if (Object.hasOwn(TAB_PAGE, tab)) return TAB_PAGE[tab];
  }
  // A hub has no page of its own: open its first tab.
  if (BY_ID.get(id)?.hub) return PAGES.find((p) => p.parent === id)?.id ?? "overview";
  return id;
}

/** The menu entry that holds `id`: its parent, or itself. */
export function entryOf(id: string): string {
  return BY_ID.get(id)?.parent ?? id;
}

/** The sidebar: groups in order with the entries to list, each with the pages it shows as tabs.
 *  `engineIds` are the pages the engine's settings land on, or `null` before they load (engine
 *  pages stay listed while loading). An entry whose pages are all hidden is not listed. */
export function navGroups(opts: { project: boolean; engineIds: ReadonlySet<string> | null }): { id: NavGroupId; title: string; pages: NavEntry[] }[] {
  const extra = opts.engineIds ? [...opts.engineIds].filter((id) => !BY_ID.has(id)).flatMap((id) => pageInfo(id) ?? []) : [];
  const all = [...PAGES, ...extra];
  const shown = (p: NavPage) => !p.hub && (!p.engineOnly || (opts.project && (opts.engineIds === null || opts.engineIds.has(p.id))));
  return NAV_GROUPS.map((g) => ({
    ...g,
    pages: all
      .filter((p) => p.group === g.id && !p.parent)
      .map((p) => {
        const members = [p, ...all.filter((c) => c.parent === p.id)].filter(shown);
        return { ...p, noProject: members.some((m) => m.noProject), members };
      })
      .filter((p) => p.members.length),
  })).filter((g) => g.pages.length);
}
