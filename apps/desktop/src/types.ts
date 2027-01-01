// Mirrors `src-tauri/src/view.rs`: the snapshot the Rust side publishes as the `snapshot` event.
import type { RoleReadiness } from "./roleInventory";

export type Connection =
  | { state: "starting" }
  | { state: "live"; model: string; engineVersion: string | null }
  | { state: "preview" }
  | { state: "failed"; error: string; problem: EngineProblem; /** The next step, when the system named why the engine may not run. */ hint?: string | null }
  | { state: "ended" };

/** What the UI can offer for a failed connection; mirrors `updates::EngineProblem`. */
export type EngineProblem = "missing" | "unlaunchable" | "incompatible" | "other";

/** `dial update --check --json`, as the engine reports it (`updates::EngineStatus`). */
export interface EngineStatus {
  current: string;
  latest: string | null;
  update_available: boolean;
  installation: string;
  method: string;
  can_update: boolean;
  update_command: string;
  error: string | null;
}

/** Mirrors `updates::EngineUpdateView`. */
export type EngineUpdateView =
  | { state: "checked"; status: EngineStatus }
  | { state: "unsupported"; detail: string }
  | { state: "missing"; error: string }
  | { state: "unlaunchable"; error: string }
  | { state: "failed"; error: string };

export interface Workspace {
  root: string;
  display: string;
  name: string;
}

export interface Session {
  id: string;
  title: string;
  meta: string;
  /** The latest request, clipped; shown in the hover preview. */
  lastMessage?: string;
  empty?: boolean;
  openElsewhere?: boolean;
  pinned: boolean;
  selected: boolean;
  /** A turn runs in it, on screen or in the background. */
  running: boolean;
  /** An approval or a question in it waits for the user. */
  waiting: boolean;
  /** Current tab only; absent on history rows with no live owner. */
  activity?: 'queued' | 'running' | 'waitingForBackground' | 'needsApproval' | 'needsAnswer' | 'done' | 'failed' | 'cancelled' | 'unknown' | 'idle';
}

export type ToolState = "running" | "succeeded" | "failed" | "unknown";
export type ToolActivity = "read" | "inspect" | "search" | "write" | "edit" | "run" | "jobs"
  | "verify" | "verifyPlan" | "web" | "webSearch" | "image" | "plan" | "workers" | "ask" | "other";

export type TranscriptOutcome = "toolError" | "blocked" | "skipped" | "timedOut" | "aborted"
  | "invalidInvocation" | "unsupportedOperation" | "providerUnavailable" | "cancelled" | "expectedExit"
  | "commandFailed" | "commandSucceeded" | "checkFailed" | "checkPassed" | "checkReused" | "checkIncomplete";

export interface Block {
  caption: string;
  text: string;
}

/** Wiring Dial proposed, already checked against the board's pins. */
export type BoardWiring = { board: string; title: string; wires: { part: string; pin: string; via: string | null }[]; steps: string[]; warnings: string[] };
export type BoardCardView = { kind: "wiring"; plan: BoardWiring }
  | { kind: "firmware"; state: "working" | "pending" | "failed" | "crashed" | "unverified" | "uploaded" | "verified" | "running"; text: string };

export interface ToolEntry {
  kind: "tool";
  key: string;
  toolId?: string;
  label: string;
  activity: ToolActivity;
  target: string;
  tone: string | null;
  check: boolean;
  state: ToolState;
  outcome?: TranscriptOutcome | null;
  retryKey?: string | null;
  progress: string | null;
  editPreview?: string;
  input: Block | null;
  output: Block | null;
  search?: {
    provider: string | null;
    note: string | null;
    cached: boolean;
    intent: string | null;
    locked?: string | null;
    results: { title: string; url: string; snippet: string;
      origin?: { branch: string; provider: string | null; cached: boolean } | null }[];
  };
  changedPaths: string[];
  /** The paths were seen to change while a command ran, not reported by the tool itself. */
  pathsObserved?: boolean;
  /** Lines each changed file gained and lost, as the call reported them (workspace-relative). */
  lineCounts?: { path: string; added: number; removed: number }[];
  /** Absolute paths of images the call wrote or viewed (an `image_gen`, a written image, a `read`); shown in the row. */
  images: string[];
  facts: string[];
  /** Requested utterance, including when playback fails. */
  spoken?: string | null;
  /** Wiring or a firmware result, drawn as a card in place of the row. */
  board?: BoardCardView;
  /** The model response that requested the call; adjacent calls with the same number were batched. */
  batch?: number;
}

export type Entry =
  | { kind: "user"; text: string; images: number; identityName?: string | null; voice?: boolean }
  | { kind: "assistant"; text: string; reasoning: string; streaming: boolean; abandoned: boolean; speechQueued?: boolean; voiceState?: 'queued' | 'speaking' | 'spoken' | 'unavailable' | 'interrupted' }
  | ToolEntry
  | { kind: "received"; sender: string; text: string; source: "live" | "workerNotice" | "peerNotice" | "journal" }
  | { kind: "notice"; message: string; lane: string | null; noticeKind: string | null; speechQueued?: boolean }
  | { kind: "error"; message: string };

export type {
  OperationAction,
  OperationState,
  OperationView,
  WaitingReason,
} from "@kiidxatlas/dial-protocol";
import type { OperationView } from "@kiidxatlas/dial-protocol";

export interface Approval {
  approvalId: string;
  tool: string;
  summary: string;
  preview?: { session: string | null; project: string | null; unavailableReason: string | null; undo?: string | null } | null;
  operation?: OperationView | null;
}

export interface QuestionOption {
  label: string;
  description: string | null;
  preview: string | null;
}

export interface QuestionItem {
  id: string;
  header: string | null;
  text: string;
  options: QuestionOption[];
  /** Several options may be chosen. */
  multi: boolean;
  /** Index of the option the agent suggests. */
  recommended: number | null;
}

/** The agent's open question; an empty `id` means it cannot be answered from the app. */
export interface Question {
  id: string;
  items: QuestionItem[];
  operation?: OperationView | null;
}

/** The user's answer to one `QuestionItem`. */
export interface Answer {
  id: string;
  selected: string[];
  custom: string | null;
  /** Image files attached to the free text, by path. */
  images?: string[];
  /** Pasted images as base64; the app saves them and sends their paths. */
  inlineImages?: string[];
}

export interface Task {
  text: string;
  status: string;
}

export interface Change {
  path: string;
  dir: string;
  name: string;
  revision: number;
}

export interface Stats {
  running: number;
  succeeded: number;
  failed: number;
}

/** The model in force. `provider` is empty until the engine reported its full state. */
export interface ModelInfo {
  provider: string;
  modelId: string;
  label: string;
  local?: boolean;
  managedLocal?: boolean;
  horizonKv?: boolean;
  resident?: boolean;
  systemMemoryBytes?: number | null;
  /** The session's reasoning level; `null` runs the model's default. */
  thinking: string | null;
  defaultThinking: string | null;
  levels: string[];
  thinkingSettable: boolean;
  /** Whether the model takes image attachments; `null` while unknown. */
  acceptsImages: boolean | null;
  /** Whether audio and video go to the model as files instead of frames and a transcript. */
  acceptsAudio?: boolean;
  acceptsVideo?: boolean;
}

export interface MemoryFit {
  fit: "fits" | "tight" | "wont_fit" | "unknown" | string;
  weightsBytes: number;
  kvBytes: number;
  residentBytes: number;
  memoryBytes: number | null;
  contextTokens: number;
  maxContextTokens: number;
}
/** One model the selected worker can switch to. */
export interface ModelOption {
  provider: string;
  modelId: string;
  label: string;
  /** Creation time reported by the provider, in Unix seconds. */
  createdAt?: number;
  contextWindow: number | null;
  reasoning: boolean;
  /** Reasoning levels this model accepts, and its own default. */
  thinkingLevels?: string[];
  defaultThinking?: string;
  vision: boolean;
  /** Native audio and video input. */
  audio?: boolean;
  video?: boolean;
  /** The main model, a favorite, a profile or a role in the user's Dial config. */
  configured: boolean;
  /** Saved in `model_favorites`. */
  favorite?: boolean;
  local: boolean;
  /** Present in the provider's live `/models` or account listing. */
  listed?: boolean;
  /** Only from a static bundled catalog (not configured, local, or live-listed). */
  catalogOnly?: boolean;
  localEngine?: {
    selected: string;
    choices: string[];
    setting: string;
    default?: string | null;
    installed?: Record<string, boolean>;
  } | null;
  memoryFit?: MemoryFit | null;
  roleReadiness?: RoleReadiness;
}
export interface TranscriptHit {
  session_id: string;
  entry_id: string;
  role: string;
  snippet: string;
  preview: string;
  title: string;
}

export interface TranscriptResults {
  hits: TranscriptHit[];
  has_more: boolean;
}

export interface LocalModelRemoval {
  label: string;
  folder: string;
  bytes: number;
  source: string;
  deleted: boolean;
}

/** A file chosen by path or pasted inline. Only supported raster images have a preview URL. */
export type Attachment = {
  key: string;
  name: string;
  url: string | null;
  /** Video or audio the user chose to send without frames and transcript. */
  skipMedia?: boolean;
} & ({ path: string; data: null } | { path: null; data: string });

/** Request-local telemetry; older engines can run a turn without reporting any. */
export interface ModelProgress {
  phase: "loading" | "processing" | "generating";
  processedTokens?: number | null;
  promptTokens?: number | null;
  outputTokens?: number | null;
  tokensPerSecond?: number | null;
  rateSource?: "native" | "observed" | "estimated" | "request" | "unknown" | null;
  firstOutputMs?: number | null;
  loadSecs?: number | null;
  requestSecs?: number | null;
  prefillTokensPerSecond?: number | null;
  requestTokensPerSecond?: number | null;
  cachedTokens?: number | null;
  etaSecs?: number | null;
  estimated?: boolean;
}
export type ApprovalMode = "readonly" | "ask" | "write" | "auto";

export interface CollabTask {
  id: number;
  goal: string;
  state: "queued" | "running" | "done" | "failed" | string;
}

export interface CollabDelegation {
  id: number;
  goal: string;
  prompt: string;
  sessionId: string | null;
  state: "queued" | "running" | "needs_approval" | "needs_answer" | "stopping" | "cancelled" | "done" | "failed" | "idle" | "unknown" | string;
  summary: string | null;
  startedAt?: number | null;
  updatedAt?: number;
  /** Facts the app measured for this job's session; absent or null fields are unknown. */
  liveness?: CollabDelegationLiveness | null;
}

export interface CollabDelegationLiveness {
  /** Unix seconds of the last engine message or journal write. */
  lastActivityAt: number | null;
  /** The running tool and its argument, or where the session's last turn ended. */
  step: string | null;
  journalLines: number | null;
  /** What the session's journal shows it did; session text, so untrusted. Absent when empty. */
  progress?: CollabDelegationProgress;
}

export interface CollabDelegationProgress {
  recentTools: string[];
  verdict: string | null;
  filesModified: string[];
  filesTotal: number;
  pending: string | null;
  lastText: string | null;
}

export interface CollabNote {
  id: number;
  kind: string;
  text: string;
  createdAt?: number;
  updatedAt?: number;
}

export interface CollabLead {
  id: number;
  title: string;
  why: string;
  source: string | null;
  createdAt?: number;
}

export interface CollabProposal {
  id: number;
  kind: string;
  title: string;
  detail: string;
  createdAt?: number;
}

export interface CollabFinding {
  id: number;
  goal: string;
  result: string;
  failed: boolean;
  finishedAt?: number | null;
}

export interface CollabMind {
  tasks: CollabTask[];
  delegations: CollabDelegation[];
  delegationNotice?: string | null;
  notes: CollabNote[];
  leads: CollabLead[];
  proposals: CollabProposal[];
  findings: CollabFinding[];
  episodes?: [at: number, text: string][];
  checkInAt: number | null;
  held: boolean;
  stepsLeft: number;
}

export type CompanionChats = { selected: string; chats: { id: string; title: string }[] };
export type CompanionChatChange = { expected: string } & (
  | { action: 'create' }
  | { action: 'select'; chatId: string }
  | { action: 'delete'; chatId: string; title: string }
  | { action: 'rename'; chatId: string; title: string }
);

export interface PendingChange { method: string; params: Record<string, any> }
export interface PendingChanges {
  model: { provider: string; modelId: string } | null;
  /** A level, or `default` for the model's own. */
  thinking: string | null;
  preset: string | null;
  changes: PendingChange[];
}

export interface Snapshot {
  platform: string;
  appleSilicon: boolean;
  /** `null` until a folder is opened: the UI shows the welcome screen. */
  workspace: Workspace | null;
  connection: Connection;
  engineId?: number | null;
  title: string;
  model: ModelInfo | null;
  models: ModelOption[];
  settingsPage: SettingsPage | null;
  approval: ApprovalMode | "yolo" | null;
  loadingLocalModel?: string | null;
  /** Choices the engine has not confirmed yet, usually because a turn is running. */
  pendingChanges?: PendingChanges | null;
  localLoadFailure?: { sessionId: string; provider: string; modelId: string; error: string } | null;
  sessionId: string | null;
  collabSessionId?: string | null;
  collabChats?: CompanionChats;
  /** Sessions Companion ran for itself (research, delegated work, earlier Companion chats). */
  collabSessions?: string[];
  /** Populated only when the active session on screen is the project's Companion chat. */
  collabMind?: CollabMind | null;
  startupDraftKey?: string | null;
  historyLoading: boolean;
  showThinking: boolean;
  turnRunning: boolean;
  turnStartedAtMs?: number | null;
  waitingForBackground?: boolean;
  /** Names of the background jobs that wait is for. */
  waitingJobs?: string[];
  compacting?: boolean;
  backgroundCompacting?: boolean;
  modelProgress?: ModelProgress | null;
  extensionProgress?: { revision: number; phase: string } | null;
  runtimeProgress?: { id: number; phase: string } | null;
  lastInference?: ModelProgress | null;
  /** Output tokens reported since the latest prompt, across all of its model calls. */
  turnOutputTokens?: number | null;
  canSend: boolean;
  sessions: Session[];
  entries: Entry[];
  turnFiles?: Record<number, TurnFiles>;
  approvals: Approval[];
  question: Question | null;
  plan: Task[];
  changes: Change[];
  stats: Stats;
  sessionReview?: SessionReview | null;
  /** How full the conversation is; `null` until the engine reports it. */
  context: ContextView | null;
  voice: VoiceView;
}

export interface SessionReview {
  critical: boolean;
  live_reasoning_ms?: number | null;
  thresholds?: Record<'reasoning' | 'reads' | 'repeats' | 'wandering', number>;
  metrics: { label: string; score: number | null; prior: number | null; detail: string }[];
}

export type ProofState = "passed" | "regression" | "pre_existing_failure" | "new_failure" | "stale" | "not_run" | "unknown";

export interface ChangesetFile {
  path: string;
  writers?: string[];
  overlap?: string | null;
  later_turns?: number[];
  contract_rules?: string[];
}

export interface ChangesetGroup {
  id: string;
  label: string;
  intent: string;
  contract_rules?: string[];
  files: ChangesetFile[];
}

export interface ChangesetCheck {
  name: string;
  command: string;
  status: string;
  proof_state: ProofState;
  baseline_status?: string | null;
  required_by_contract?: string[];
  ran: boolean;
  current: boolean;
  /** An earlier pass with unchanged inputs stood in for running it again. */
  reused?: boolean;
}

export interface ChangesetSummary {
  files_changed: number;
  checks_passed: number;
  checks_failed: number;
  regressions: number;
  pre_existing_failures: number;
  checks_stale: number;
  checks_not_run: number;
  /** Attempted without a verdict. Absent in older records, which counted these as failed. */
  checks_unknown?: number;
  /** How many of `checks_passed` were reused. */
  checks_reused?: number;
}

export interface ChangesetContract {
  active: boolean;
  block_regressions: boolean;
  triggered_rules?: string[];
  missing_required_checks?: string[];
}

export interface TurnChangeset {
  checkpoint_turn?: number | null;
  outcome: string;
  groups: ChangesetGroup[];
  checks: ChangesetCheck[];
  summary: ChangesetSummary;
  contract: ChangesetContract;
  uncheckpointed_shell_commands: number;
  uncheckpointed_extension_calls: number;
}

export type TurnLineCount = { path: string } & (
  | { added: number; removed: number }
  | { binary: true }
  | { overlap: string }
);
export interface TurnFiles {
  paths: string[];
  incomplete: string | null;
  changeset?: TurnChangeset | null;
  lineCounts?: TurnLineCount[];
}

export type VoicePhase = "off" | "starting" | "waiting" | "listening" | "thinking" | "speaking" | "paused";

/** Hands-free voice mode and the current chat's automatic speech preference. */
export interface VoiceView {
  phase: VoicePhase;
  /** Replies are shown as text instead of read aloud; the microphone keeps listening. */
  muted: boolean;
  spokenReplies?: boolean;
  /** What the microphone last heard and sent. */
  heard: string | null;
  /** Why the microphone closed, when it was not the user's choice. */
  problem: string | null;
  acceptedImages?: string[];
  /** The microphone level, 0 to 100. */
  level: number;
  /** Input reported when the microphone opened, not the saved preference. */
  source?: string | null;
  /** An utterance is being heard. */
  hearing: boolean;
  hearingId?: number | null;
  speechPreview?: string | null;
  heldToken?: string | null;
  pushToTalk?: boolean;
  utteranceImages?: boolean;
  /** Something is being read aloud. */
  reading: boolean;
  /** The session microphone is open: speech is heard at any time, including during a turn or a reply. */
  listening: boolean;
  micPending?: "opening" | "recovering" | null;
  micAttempt?: number | null;
  /** Saved preference, not evidence of an open microphone. */
  wakeEnabled?: boolean;
  /** Local wake-word mode is armed; wakeActive means the follow-up window is open. */
  wakeWord?: boolean;
  wakeActive?: boolean;
  wakePreview?: string | null;
  /** The selected Companion's confirmed microphone state, including from a background tab. */
  companionWake?: 'standby' | 'active' | null;
  /** What the user said that waits, in order, to be sent once Dial is free. */
  queued: string[];
}

export interface ContextView {
  tokens: number;
  /** Effective window, falling back to catalog capacity on older engines. */
  window: number | null;
  /** Actual loaded window reported by a local server, when probed. */
  loadedWindow?: number | null;
  /** Requested window from settings before server/hardware capping. */
  requestedWindow?: number | null;
  estimated: boolean;
}
/** A snapshot with an open folder; everything but the welcome screen renders one. */
export type OpenSnapshot = Snapshot & { workspace: Workspace };

export type Decision = "allow" | "always" | "project" | "deny";

// Mirrors `src-tauri/src/settings.rs`: the settings page, published as the `settings` event.

export interface Choice {
  value: string;
  label: string;
  /** Distinguishes choices whose persisted values are identical. */
  id?: string;
  /** Other settings saved with this choice (an image model's endpoint and protocol). */
  with?: Record<string, unknown>;
}

/** What a text setting names, so the page can offer a picker instead of a text box. */
export type TextHint = "plain" | "model" | "provider" | "program" | "file" | "folder" | "url" | "envVar" | "microphone";

export type SettingControl =
  | { type: "toggle" }
  | { type: "select"; options: Choice[] }
  | { type: "number"; min: number | null; max: number | null; step: number | null; integer: boolean; auto: boolean; unit: string | null }
  | { type: "text"; suggestions: Choice[]; hint: TextHint }
  | { type: "list" }
  | { type: "table" };

export interface Setting {
  key: string;
  label: string;
  description: string;
  tab: string;
  section: string;
  control: SettingControl;
  /** The effective value: saved, or the default. */
  value: unknown;
  default: unknown;
  modified: boolean;
  /** Holds a credential: hidden and not editable here. */
  redacted: boolean;
  /** Takes effect when the engine restarts. */
  restart: boolean;
  /** The saved layer that sets it; absent for defaults and on engines that do not report it. */
  source?: SettingScope;
  /** Layer per immediate table member; the table's own source is only an aggregate. */
  memberSources?: Record<string, SettingScope>;
  /** Saved layer per effective leaf, relative to the table key. */
  leafSources?: Record<string, SettingScope>;
}

export interface SettingsPage {
  /** Wire revision of the newest successful saved-value read on the enclosing worker. */
  savedRevision: number;
  tabs: string[];
  settings: Setting[];
}

/** Where a setting is saved: for every project, or this one only. */
export type SettingScope = "global" | "project";

// The workspace panels (files.rs, browser.rs, terminal.rs).

export interface DirEntry {
  name: string;
  /** Relative to the workspace, `/`-separated. */
  path: string;
  dir: boolean;
}

export interface FileView {
  path: string;
  /** `null` for binary files. */
  text: string | null;
  size: number;
  truncated: boolean;
  /** SHA-256 hex digest of the complete file when not truncated. */
  sha256?: string;
}

export type DiffScope = "all" | "unstaged" | "staged";

export interface DiffView {
  path: string;
  /** Unified diff; empty without uncommitted changes. */
  diff: string;
  truncated?: boolean;
  /** `checkpoint`: no Git repository; compared with Dial's saved copy from before its edits. */
  base: "head" | "index" | "untracked" | "checkpoint";
  deleteOnRevert: boolean;
  nested?: boolean;
  conflicted?: boolean;
}

/** Where the browser panel sits, in logical window pixels. */
export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface BrowserState {
  url: string;
  title: string;
  loading: boolean;
  activeTab: number;
  tabs: { id: number; url: string; title: string }[];
}

export interface PageInfo {
  url: string;
  title: string;
  selection: string;
  text: string;
  errors: string[];
}

export type TerminalEvent = { kind: "data"; id: number; data: string } | { kind: "exit"; id: number };
