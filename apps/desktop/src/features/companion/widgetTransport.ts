import type { CollabFinding, CompanionChatChange, CompanionChats, ModelOption } from "../../types";

export type Approval = { id: string; tool: string; summary: string };
/** A question Companion asked. `answerable` ones are answered right in the companion. */
export type Question = { id: string; text: string; options: string[]; answerable: boolean };
export type Lead = { id: number; title: string; why: string; source: string | null };
/** Read-only research Companion's worker runs on its own. */
export type Task = { id: number; goal: string; state: 'queued' | 'running' | 'done' | 'failed' };
/** A real Dial session Companion spun up or is tracking. */
export type Delegation = {
  id: number;
  goal: string;
  prompt: string;
  sessionId: string | null;
  state: 'queued' | 'running' | 'needs_approval' | 'needs_answer' | 'stopping' | 'cancelled' | 'done' | 'failed' | 'idle' | 'unknown';
  startedAt?: number | null;
  summary: string | null;
};
/** A remembered goal, decision, or note shared with the user. */
export type Note = { id: number; kind: string; text: string };
/** Something that changes the project or the world; it waits for the user's OK. */
export type Proposal = { id: number; kind: string; title: string; detail: string };
/** Companion's own work: research, delegated sessions, notes, leads, proposals, and whether it is held. */
export type Mind = {
  tasks: Task[];
  delegations?: Delegation[];
  notes?: Note[];
  leads: Lead[];
  proposals: Proposal[];
  findings: CollabFinding[];
  checkInAt: number | null;
  held: boolean;
  stepsLeft: number;
};

export type Live = {
  working: boolean;
  reading?: boolean;
  wakeWord?: boolean;
  activity: string | null;
  partial: string | null;
  transcript?: string | null;
  speechPreview?: string | null;
  pushToTalk?: boolean;
  acceptedVoiceImages?: string[];
  hearingId?: number | null;
  utteranceImages?: boolean;
  approval: Approval | null;
  question: Question | null;
  image?: string | null;
};

export type View = {
  revision: number;
  generation: number | null;
  reply: [number, string] | null;
  expanded: boolean;
  live?: Live;
  voice?: string | null;
  notice?: [number, string] | null;
  model?: string | null;
  project?: string | null;
  speakReplies?: boolean;
  canCapture?: boolean;
  capturePaused?: boolean;
  globalLiveKey?: boolean;
  pttArmed?: boolean;
  pttHeld?: boolean;
  toggleLive?: boolean;
  mind?: Mind | null;
  chats?: CompanionChats;
};

export type ImageResult = { url: string; name?: string; path?: string };
export type CaptureMode = 'region' | 'window' | 'screen';
export type SurfaceLink = { label: string; host: string; url: string };

export type ModelMenu = { choices: ModelOption[]; current: [string, string] | null };

export type Transport = {
  subscribe: (update: (view: View) => void) => Promise<() => void>;
  changeChat: (generation: number, change: CompanionChatChange) => Promise<void>;
  /** `images` are supported raster image bytes in base64 without a data: prefix. */
  send: (generation: number, text: string, images?: string[], live?: { guide: boolean; instruction: string }) => Promise<void>;
  /** `remember` saves the folded state for the next time the widget opens. */
  expand: (generation: number, expanded: boolean, remember?: boolean) => Promise<void>;
  drag: (generation: number) => Promise<void>;
  focusEditor?: (generation: number) => Promise<void>;
  abort: (generation: number) => Promise<void>;
  approve: (generation: number, approvalId: string, decision: 'allow' | 'deny') => Promise<void>;
  /** Answer the open question with a suggested `choice` or the user's own `text`. */
  answer: (generation: number, questionId: string, choice: string | null, text: string | null) => Promise<void>;
  /** Let Companion keep researching on its own, or hold it until the user lets it go. */
  autonomy: (generation: number, enabled: boolean) => Promise<void>;
  /** Automatic updates wait while the user has an unsent draft. */
  draft?: (generation: number, drafting: boolean) => Promise<void>;
  /** Start a project + memory research pass, optionally focused on a specific topic. */
  research: (generation: number, topic?: string | null) => Promise<void>;
  open: (generation: number) => Promise<void>;
  close: (generation: number) => Promise<void>;
  voice: (generation: number, images?: { id: string; data: string; utteranceId?: number }[], updateOnly?: boolean) => Promise<void>;
  ptt?: (generation: number, enabled: boolean) => Promise<void>;
  voiceSetup: (generation: number, ...args: Parameters<import('../../voiceSetup').VoiceSetupRequest>) => ReturnType<import('../../voiceSetup').VoiceSetupRequest>;
  models: (generation: number) => Promise<ModelMenu>;
  chooseModel: (generation: number, provider: string, modelId: string) => Promise<void>;
  prefs: (generation: number, speakReplies: boolean) => Promise<void>;
  image: (generation: number, uri: string) => Promise<ImageResult>;
  openUrl: (generation: number, url: string) => Promise<void>;
  capture?: (generation: number, mode: CaptureMode) => Promise<string | null>;
  point?: (generation: number, x: number | null, y: number | null) => Promise<void>;
  screenChange?: (generation: number, before: string, after: string) => Promise<string>;
  cancelCapture?: (generation: number) => Promise<void>;
};

export const idle: Live = { working: false, activity: null, partial: null, approval: null, question: null };

/** The text the reply area shows: the streamed answer while a turn runs, else the last reply. */
export function shownText(view: View): string {
  const live = view.live ?? idle;
  if (live.working && live.partial) return live.partial;
  return view.reply?.[1] ?? '';
}

/** Companion is waiting on the user's answer, so the composer answers instead of being blocked. */
export function awaitingAnswer(live: Live): boolean {
  return !!live.question?.answerable && !live.approval;
}

/** The one status line: a fresh notice wins over the running activity. */
export function statusLine(view: View, local: string): string {
  return local || view.notice?.[1] || view.live?.activity || view.voice || '';
}

/** One quiet line about Companion's own work, for when nothing else is happening. */
export function asideLine(mind: Mind | null | undefined): string {
  if (!mind) return '';
  const running = mind.tasks.find((task) => task.state === 'running');
  const queued = mind.tasks.find((task) => task.state === 'queued');
  const delegations = mind.delegations ?? [];
  const blocked = delegations.find((d) => d.state === 'needs_approval' || d.state === 'needs_answer');
  const working = delegations.find((d) => d.state === 'running');
  const pending = delegations.find((d) => d.state === 'queued');
  const unknown = delegations.find((d) => d.state === 'unknown');
  const stalled = delegations.find((d) => d.state === 'idle');
  const waiting = mind.proposals.length;
  const parts = [
    blocked ? `${blocked.state === 'needs_approval' ? 'needs your ok' : 'waiting on you'}: ${blocked.goal}` : '',
    working ? `${working.startedAt === null ? 'starting' : 'working on'}: ${working.goal}` : pending ? `queued: ${pending.goal}` : '',
    stalled ? `stalled: ${stalled.goal}` : '',
    unknown ? `status unknown: ${unknown.goal}` : '',
    running ? `researching: ${running.goal}` : '',
    !running && queued ? (mind.held ? 'research paused' : mind.stepsLeft === 0 ? 'research waiting to resume' : `queued: ${queued.goal}`) : '',
    !running && !queued && mind.findings?.length ? `${mind.findings.length} research ${mind.findings.length === 1 ? 'result' : 'results'}` : '',
    waiting ? `${waiting === 1 ? 'one thing' : `${waiting} things`} waiting on your ok` : '',
  ].filter(Boolean);
  return parts.join(' · ');
}

/** Extract unique http(s) links from markdown or plain text for a scannable sources bar. */
export function extractLinks(markdown: string): SurfaceLink[] {
  if (!markdown) return [];
  const seen = new Set<string>();
  const links: SurfaceLink[] = [];
  const push = (rawUrl: string, rawLabel?: string) => {
    const cleaned = rawUrl.replace(/[),.;:!?]+$/, '');
    try {
      const parsed = new URL(cleaned);
      if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') return;
      const href = parsed.toString();
      if (seen.has(href)) return;
      seen.add(href);
      const host = parsed.hostname.replace(/^www\./, '');
      const label = rawLabel?.trim() && !/^https?:\/\//i.test(rawLabel.trim()) ? rawLabel.trim() : host;
      links.push({ label, host, url: href });
    } catch {
      // Ignore malformed URLs while streaming.
    }
  };
  for (const match of markdown.matchAll(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g)) {
    push(match[2], match[1]);
  }
  for (const match of markdown.matchAll(/https?:\/\/[^\s<>()[\]"'`]+/g)) {
    push(match[0]);
  }
  return links.slice(0, 6);
}

/** Human-readable source label for a tool/evidence image. */
export function imageSourceLabel(image: ImageResult | null | undefined, uri: string | null | undefined): string {
  const raw = image?.name?.trim() || image?.path?.trim() || uri?.trim() || '';
  if (!raw) return 'Image from this turn';
  const normalized = raw.replace(/^file:\/\//i, '').replace(/\\/g, '/');
  const base = normalized.split('/').filter(Boolean).pop() ?? normalized;
  return base || raw;
}
