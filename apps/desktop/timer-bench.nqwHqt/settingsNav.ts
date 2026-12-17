// How Settings is organised: one list of pages, grouped by what you are trying to do rather than
// by which part of Dial owns a setting. The engine's settings are filed onto these pages by tab,
// section and key, so a page can show the app's own controls and the engine's side by side.
// Pure, so it can be tested without the app.

export type NavGroupId = "general" | "models" | "agent" | "features" | "project" | "system" | "advanced";

export const NAV_GROUPS: { id: NavGroupId; title: string }[] = [
  { id: "general", title: "General" },
  { id: "models", title: "Models" },
  { id: "agent", title: "Agent" },
  { id: "features", title: "Features" },
  { id: "project", title: "This project" },
  { id: "system", title: "System" },
  { id: "advanced", title: "Advanced tools" },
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
}

export const PAGES: NavPage[] = [
  // General
  { id: "overview", label: "Overview", icon: "gear", group: "general", noProject: true, about: "The settings most people change, in one place.", words: "essentials common quick" },
  { id: "appearance", label: "Appearance", icon: "sun", group: "general", noProject: true, engineTitle: "Display & terminal", about: "Theme, zoom, what answers draw, the background behind sessions, and how the terminal looks.", words: "theme dark light system zoom in out size background image wallpaper dim companion rainy day cafe café interactive cards diagrams charts mermaid calculator answers terminal symbols composer status line display motion" },
  { id: "notifications", label: "Notifications", icon: "bell", group: "general", noProject: true, engineTitle: "Terminal notifications", about: "Alerts while Dial works in the background.", words: "alert notify desktop notifications sound finished needs you bell" },
  { id: "keyboard", label: "Keyboard & input", shortLabel: "Keyboard", icon: "keyboard", group: "general", engineOnly: true, about: "Shortcuts, the mouse, and what Enter does while Dial works.", words: "keys shortcuts keybindings mouse enter terminal input" },
  { id: "voice", label: "Voice", icon: "mic", group: "general", noProject: true, about: "Microphone, speech volume, read-aloud, dictation, live voice and the wake word.", words: "speech tts stt read aloud dictation whisper piper kokoro say live voice wake word hey dial microphone mic input source device volume loud quiet speaker barge talk over instructions" },
  // Models
  { id: "providers", label: "Providers & accounts", shortLabel: "Providers", icon: "globe", group: "models", noProject: true, about: "Sign in to a model provider or configure an API key.", words: "models login sign in out account authentication credentials api key token subscription hosted setup anthropic openai" },
  { id: "library", label: "Model library", shortLabel: "Library", icon: "download", group: "models", noProject: true, about: "Discover and select chat, image, embedding, and decision models.", words: "models download language chat image generation diffusion embedding embeddings semantic memory decision judge laya typesafe ollama hugging face local delete mlx gguf cache" },
  { id: "roles", label: "Roles & presets", shortLabel: "Roles", icon: "list", group: "models", about: "Which model handles which job, and saved setups to switch between.", words: "models role preset profile chat image embedding decision judge laya thinking helper model" },
  { id: "model", label: "Model behavior", shortLabel: "Behavior", icon: "brain", group: "models", engineOnly: true, about: "Which model answers, how it reasons, and how much it reads and writes.", words: "context requests sampling temperature reasoning thinking cache warming project understanding" },
  { id: "compaction", label: "Compaction", icon: "compress", group: "models", engineOnly: true, about: "Choose when Dial reduces the history sent to the model and what it keeps.", words: "context history summary threshold trigger tokens percent" },
  { id: "images", label: "Image generation", shortLabel: "Images", icon: "image", group: "models", about: "Which model makes images, and how it renders them.", words: "models image picture flux diffusion steps seed lora strength size quality moderation edit background mlx serve stable" },
  { id: "usage", label: "Usage & stats", shortLabel: "Usage", icon: "activity", group: "models", noProject: true, about: "Plan limits, tokens and cost.", words: "this project subscription rate limits spending" },
  // Agent
  { id: "safety", label: "Safety & permissions", shortLabel: "Permissions", icon: "shield", group: "agent", engineTitle: "Approvals, sandbox & secrets", about: "When Dial asks first, what the sandbox allows, what it may never do, and folders outside the project it may use.", words: "approval ask sandbox strict dev secrets permissions allow deny rules extra folders directories portable isolation" },
  { id: "tools", label: "Tools", icon: "terminal", group: "agent", engineOnly: true, about: "The tools Dial uses: shell, browser, search, language servers and more.", words: "shell browser web search lsp language servers editing verification subagents worktree plan mode commit screen replay" },
  { id: "memory", label: "Memory", icon: "pin", group: "agent", engineTitle: "Memory settings", about: "Facts Dial remembers for this project and for you, and how it remembers them.", words: "facts remember semantic rollout hindsight decision memory" },
  // Features
  { id: "companion", label: "Companion", icon: "chat", group: "features", noProject: true, about: "Choose the models Companion uses and open its project memory.", words: "sidebar conversation model work model task workers memory" },
  { id: "types", label: "Types", icon: "folder", group: "features", noProject: true, about: "Choose a model for new Type chats, where Types are saved, and whether they appear in the sidebar.", words: "type default conversation model collection save project folder global location storage" },
  { id: "identities", label: "Identities", icon: "identity", group: "features", noProject: true, about: "See every Identity, including ones shown only in other projects, and choose whether Identities appear in the sidebar.", words: "persona project scope all projects only this project" },
  // This project
  { id: "skills", label: "Skills", icon: "book", group: "project", about: "Reusable procedures for bigger tasks." },
  { id: "extensions", label: "Extensions", icon: "chip", group: "project", about: "MCP servers and other add-ons.", words: "mcp servers plugins" },
  { id: "checks", label: "Checks", icon: "check", group: "project", about: "Commands run after Dial edits files.", words: "lint test verify" },
  { id: "schedules", label: "Schedules", icon: "refresh", group: "project", about: "Prompts that run on a timer or on file changes.", words: "cron timer watch" },
  // System
  { id: "integrations", label: "Connections", icon: "link", group: "system", engineTitle: "Connection settings", about: "Hooks, SSH hosts, model profiles, computer use, the collaboration relay, MCP and provider endpoints.", words: "integrations hooks hook lifecycle pre tool use event script ssh remote host server machine key user port profile model profiles computer use screen mouse keyboard relay collaboration collab room mcp endpoint" },
  { id: "updates", label: "Updates", icon: "download", group: "system", noProject: true, about: "Update the app, engine and installed runtimes, or choose which engine Desktop runs.", words: "version upgrade install check runtime engine path binary dial_bin diagnostics warnings shell environment browser tools reconnect desktop copy" },
  { id: "health", label: "Health & setup", shortLabel: "Health", icon: "activity", group: "system", noProject: true, about: "What Dial can use on this computer, what is missing, and how to fix it.", words: "doctor setup install capability language server lsp voice kokoro read aloud whisper piper ollama llama mlx runtime path terminal command cli fix missing check" },
  { id: "storage", label: "Storage & processes", shortLabel: "Storage", icon: "files", group: "system", noProject: true, about: "What Dial keeps and runs on this computer, and safe cleanups.", words: "storage disk space gc garbage clean cleanup cache images purge archive processes ps running stop kill memory local model server rules stream" },
  // Advanced tools
  { id: "training", label: "LoRA training", shortLabel: "Training", icon: "activity", group: "advanced", about: "Train a local adapter from approved examples, then test it against the base model.", words: "models fine tune finetune dataset learn lora mlx gguf adapter training" },
  { id: "learning", label: "Learning", icon: "sparkle", group: "advanced", engineOnly: true, about: "How Dial improves from your sessions over time.", words: "agent improvement adaptive policy laya training escalation steering weights" },
  { id: "transfer", label: "Import & export", icon: "copy", group: "advanced", about: "Copy your settings to another computer, or bring them in from one.", words: "system backup restore export import transfer share" },
  { id: "advanced", label: "Advanced", icon: "gear", group: "advanced", engineOnly: true, about: "Rarely changed engine settings.", words: "system runtime local worker" },
  { id: "experimental", label: "Experimental", icon: "chip", group: "advanced", engineOnly: true, about: "Features still being tried out. They may change or go away.", words: "system" },
];

const BY_ID = new Map(PAGES.map((p) => [p.id, p]));

/** A page by id. Engine tabs this list does not know get a page of their own (`engine:<tab>`). */
export function pageInfo(id: string): NavPage | null {
  const known = BY_ID.get(id);
  if (known) return known;
  if (!id.startsWith("engine:")) return null;
  return { id, label: id.slice(7), icon: "gear", group: "advanced", engineOnly: true, about: "", words: "system" };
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
  return id;
}

/** The sidebar: groups in order with the pages to list. `engineIds` are the pages the engine's
 *  settings land on, or `null` before they load (engine pages stay listed while loading). */
export function navGroups(opts: { project: boolean; engineIds: ReadonlySet<string> | null }): { id: NavGroupId; title: string; pages: NavPage[] }[] {
  const extra = opts.engineIds ? [...opts.engineIds].filter((id) => !BY_ID.has(id)).flatMap((id) => pageInfo(id) ?? []) : [];
  const shown = (p: NavPage) => !p.engineOnly || (opts.project && (opts.engineIds === null || opts.engineIds.has(p.id)));
  return NAV_GROUPS.map((g) => ({
    ...g,
    pages: [...PAGES, ...extra].filter((p) => p.group === g.id && shown(p)),
  })).filter((g) => g.pages.length);
}
