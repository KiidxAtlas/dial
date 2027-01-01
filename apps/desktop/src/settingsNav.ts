// Grouped by what people come to do, with setup first and expert pages folded at the end. The
// engine's own tabs (schema::tabs) map onto these pages in `pageOfSetting`. Keep related editors
// as searchable tabs and preserve old page ids for command, palette and settings links.
export const NAV_GROUPS = [
  { id: "setup", title: "Set up", folded: false },
  { id: "preferences", title: "Preferences", folded: false },
  { id: "safety", title: "Safety", folded: false },
  { id: "features", title: "Features", folded: false },
  { id: "advanced", title: "Advanced", folded: true },
] as const;
export type NavGroupId = typeof NAV_GROUPS[number]["id"];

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
  /** Where everything on this page is saved. Left out when the page offers a choice or mixes them. */
  saves?: "computer" | "project" | "everywhere";
  /** A menu entry with no page of its own: it opens its first tab. */
  hub?: boolean;
}

/** A menu entry and the pages it shows as tabs, in order (itself first unless it is a hub). */
export type NavEntry = NavPage & { members: NavPage[] };

export const PAGES: NavPage[] = [
  { id: "overview", label: "Home", icon: "home", group: "setup", noProject: true, about: "What is set up, what is missing, and everyday settings.", words: "overview start setup get started essentials common quick ask about this chat status waiting context recent settings history changes undo restart" },
  { id: "updates", label: "Updates", icon: "download", group: "setup", noProject: true, saves: "computer", about: "Update the app, engine and installed runtimes, or choose which engine Desktop runs.", words: "version upgrade install check runtime engine path binary dial_bin diagnostics warnings shell environment browser tools reconnect desktop copy" },
  { id: "health", parent: "updates", label: "Health & setup", shortLabel: "Health", icon: "activity", group: "setup", noProject: true, saves: "computer", about: "What Dial can use on this computer, what is missing, and how to fix it.", words: "doctor setup install capability language server lsp voice kokoro read aloud whisper piper ollama llama mlx runtime path terminal command cli fix missing check" },
  { id: "models", label: "Models & providers", shortLabel: "Models", icon: "globe", group: "setup", hub: true, about: "Connect a provider, download local models, and choose which model does what.", words: "ai model connect" },
  { id: "providers", label: "Providers & accounts", shortLabel: "Providers", icon: "globe", group: "setup", parent: "models", noProject: true, saves: "computer", about: "Sign in to an account you have, or add an API key.", words: "models login sign in out account authentication credentials api key token subscription hosted setup anthropic claude openai chatgpt google gemini github copilot openrouter groq mistral deepseek xai grok" },
  { id: "library", label: "Local models", shortLabel: "Local", icon: "drive", group: "setup", parent: "models", noProject: true, saves: "computer", about: "Download models that run on this computer and work offline.", words: "model library discover models inference engines runtime download language chat image generation diffusion embedding embeddings semantic memory decision judge laya typesafe ollama hugging face local delete mlx gguf cache" },
  { id: "roles", label: "Roles & presets", shortLabel: "Roles", icon: "list", group: "setup", parent: "models", saves: "everywhere", about: "Which model handles which job, and saved setups to switch between.", words: "model profiles config models role preset profile chat image embedding decision judge laya thinking helper model" },
  { id: "usage", parent: "models", label: "Usage & stats", shortLabel: "Usage", icon: "activity", group: "setup", noProject: true, about: "Plan limits, tokens and cost.", words: "this project subscription rate limits spending" },
  { id: "extensions", label: "Connectors", icon: "plug", group: "setup", noProject: true, about: "Let Dial use other apps, such as GitHub, Slack or your calendar.", words: "extensions mcp servers plugins mail email calendar install add connect app integration github slack notion linear google drive" },
  { id: "skills", label: "Skills", icon: "book", group: "setup", noProject: true, about: "Ready-made instructions for bigger tasks.", words: "install add browse catalog instructions slash command" },
  { id: "websearch", label: "Web search", icon: "search", group: "setup", noProject: true, engineTitle: "Search settings", about: "Choose how Dial searches the web and add a key for a search service.", words: "internet online browse api key provider exa brave tavily perplexity kagi jina serper firecrawl parallel tinyfish google bing duckduckgo searxng" },
  { id: "appearance", label: "Appearance", icon: "sun", group: "preferences", noProject: true, engineTitle: "Display & terminal", saves: "computer", about: "Theme, zoom, what answers draw, the background behind chats, and how the terminal looks.", words: "theme dark light system zoom in out size background image wallpaper dim companion rainy day cafe café interactive cards diagrams charts mermaid calculator answers terminal symbols composer status line display motion economy mode performance battery autoplay" },
  { id: "voice", label: "Voice", icon: "mic", group: "preferences", noProject: true, about: "Microphone, speech volume, read-aloud, dictation, live voice and the wake word.", words: "speech tts stt read aloud dictation whisper piper kokoro say live voice wake word hey dial microphone mic input source device volume loud quiet speaker barge talk over instructions" },
  { id: "notifications", label: "Notifications", icon: "bell", group: "preferences", noProject: true, engineTitle: "Terminal notifications", saves: "computer", about: "Alerts while Dial works in the background.", words: "alert notify desktop notifications sound finished needs you bell" },
  { id: "keyboard", label: "Keyboard & input", shortLabel: "Keyboard", icon: "keyboard", group: "preferences", engineOnly: true, about: "Shortcuts, the mouse, and what Enter does while Dial works.", words: "keys shortcuts keybindings mouse enter terminal input" },
  { id: "safety", label: "Safety & permissions", shortLabel: "Permissions", icon: "shield", group: "safety", engineTitle: "Approvals, sandbox & secrets", about: "When Dial asks first, what the sandbox allows, what it may never do, and folders outside the project it may use.", words: "approval ask sandbox strict dev secrets permissions allow deny rules extra folders directories portable isolation" },
  { id: "privacy", label: "Privacy", icon: "privacy", group: "safety", engineOnly: true, about: "What Dial can record on this computer. Everything here is off until you turn it on.", words: "screen replay record recording capture microphone sound audio history" },
  { id: "companion", label: "Companion", icon: "chat", group: "features", noProject: true, saves: "everywhere", about: "Choose the models Companion uses and open its project memory.", words: "sidebar chat model work model task workers memory" },
  { id: "identities", label: "Identities", icon: "identity", group: "features", noProject: true, saves: "computer", about: "Choose which projects show each Identity on this computer.", words: "sidebar persona project scope all projects only this project" },
  { id: "types", label: "Types", icon: "folder", group: "features", noProject: true, saves: "computer", about: "Choose a model for new Type chats and where to save new Types.", words: "sidebar type default chat model collection save project folder global location storage" },
  { id: "routines", label: "Routines", icon: "clock", group: "features", noProject: true, saves: "project", about: "Tasks Dial runs on its own for this project: at set times, on a timer, or when files change.", words: "sidebar schedule schedules scheduled daily morning briefing time clock cron recurring automation pause resume timer watch file background service launchd systemd" },
  { id: "memory", label: "Memory", icon: "pin", group: "features", engineTitle: "Memory settings", about: "Facts Dial remembers for this project and for you, and how it remembers them.", words: "facts remember semantic rollout hindsight decision memory" },
  { id: "computer", label: "Computer & Chrome", icon: "monitor", group: "features", about: "Let Dial work in apps on this computer, or in your own Chrome tabs.", words: "computer use desktop control screen screenshots mouse keyboard click type accessibility permission chrome browser extension tabs relay" },
  { id: "model-settings", label: "Model tuning", icon: "brain", group: "advanced", hub: true, about: "How models reason, when history is compacted, and how images are made.", words: "model settings behavior" },
  { id: "model", label: "Model behavior", shortLabel: "Behavior", icon: "brain", group: "advanced", parent: "model-settings", engineOnly: true, about: "Which model answers, how it reasons, and how much it reads and writes.", words: "context requests sampling temperature reasoning thinking cache warming project understanding" },
  { id: "compaction", label: "Compaction", icon: "compress", group: "advanced", parent: "model-settings", engineOnly: true, about: "Choose when Dial reduces the history sent to the model and what it keeps.", words: "context history summary threshold trigger tokens percent" },
  { id: "images", saves: "everywhere", label: "Image generation", shortLabel: "Images", icon: "image", group: "advanced", parent: "model-settings", about: "Which model makes images, and how it renders them.", words: "models image picture flux diffusion steps seed lora strength size quality moderation edit background mlx serve stable" },
  { id: "training", saves: "everywhere", label: "LoRA training", shortLabel: "Training", icon: "activity", group: "advanced", parent: "model-settings", about: "Train a local adapter from approved examples, then test it against the base model.", words: "models fine tune finetune dataset learn lora mlx gguf adapter training" },
  { id: "tools", label: "Tools", icon: "terminal", group: "advanced", engineOnly: true, about: "The tools Dial uses: shell, browser, language servers and more.", words: "shell browser lsp language servers editing verification subagents worktree plan mode commit" },
  { id: "checks", saves: "project", label: "Checks", icon: "check", group: "advanced", parent: "tools", about: "Commands run after Dial edits files.", words: "lint test verify" },
  { id: "learning", label: "Learning", icon: "sparkle", group: "advanced", engineOnly: true, about: "How Dial improves from your chats over time.", words: "agent improvement adaptive policy laya training escalation steering weights" },
  { id: "integrations", label: "Hooks & SSH", icon: "link", group: "advanced", engineTitle: "Other connection settings", about: "Other computers Dial can work on, and your own commands to run when something happens.", words: "integrations connections hooks hook lifecycle pre tool use event script ssh remote host server machine key user port relay collaboration collab room mcp provider endpoint" },
  { id: "devices", label: "Boards & VMs", icon: "chip", group: "advanced", noProject: true, saves: "computer", about: "Serial boards and virtual machines Dial can work with.", words: "serial boards USB Arduino ESP32 hardware port console baud virtual machines VM guest hypervisor VirtualBox VMware" },
  { id: "storage", label: "Storage & processes", shortLabel: "Storage", icon: "files", group: "advanced", noProject: true, saves: "computer", about: "What Dial keeps and runs on this computer, and safe cleanups.", words: "storage disk space gc garbage clean cleanup cache images purge archive processes ps running stop kill memory local model server rules stream" },
  { id: "transfer", label: "Import & export", icon: "copy", group: "advanced", parent: "storage", about: "Copy your settings to another computer, or bring them in from one.", words: "system backup restore export import transfer share" },
  { id: "advanced", label: "Runtime", icon: "gear", group: "advanced", engineOnly: true, about: "Runtime and local worker settings.", words: "advanced system runtime local worker" },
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
};
const VOICE_SECTIONS = ["Read-aloud", "Microphone", "Dictation", "Live voice"];

/** The page an engine setting is shown on. */
export function pageOfSetting(s: { tab: string; section?: string; key: string }): string {
  if (s.tab === "Common") return "overview";
  if (s.key === "sandbox.serial_ports") return "devices";
  if (s.key === "web" || s.key.startsWith("web.")) return "websearch";
  if (s.key.startsWith("replay.")) return "privacy";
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
  features: "companion",
  schedules: "routines",
  boards: "devices",
  vm: "devices",
  search: "websearch",
  experimental: "engine:Experimental",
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

/** The app's own rows, so search can open the row and not only its page. `label` is the row's exact
 *  label on that page. Engine settings need no entry: the engine's registry lists them. */
export const APP_ROWS: { page: string; label: string; words: string }[] = [
  { page: "appearance", label: "Zoom", words: "size bigger smaller scale" },
  { page: "appearance", label: "Transcript text size", words: "font bigger smaller messages chat" },
  { page: "appearance", label: "Performance profile", words: "economy battery motion animation" },
  { page: "appearance", label: "Interactive cards", words: "answers calculator demo" },
  { page: "appearance", label: "Diagrams and charts", words: "answers mermaid" },
  { page: "overview", label: "App theme", words: "dark light system color" },
  { page: "overview", label: "Desktop notifications", words: "alerts finished needs you" },
  { page: "voice", label: "Wake word", words: "hey dial listen microphone" },
  { page: "types", label: "Default Types model", words: "type chats" },
  { page: "devices", label: "Baud rate", words: "serial speed board" },
  { page: "devices", label: "Show all serial ports", words: "bluetooth usb board" },
  { page: "computer", label: "Use my Chrome tabs", words: "browser extension relay" },
  { page: "storage", label: "Image cache", words: "disk space clear" },
  { page: "transfer", label: "Export", words: "back up settings json file" },
  { page: "transfer", label: "Import", words: "restore settings json file" },
  { page: "companion", label: "Show Companion chat in sidebar", words: "hide" },
  { page: "types", label: "Show Types in sidebar", words: "hide" },
  { page: "identities", label: "Show Identities in sidebar", words: "hide" },
  { page: "routines", label: "Show Routines in sidebar", words: "hide" },
];
