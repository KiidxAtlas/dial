import "../../styles.css";
import { Channel, invoke, isTauri } from '@tauri-apps/api/core';
import { createApp, reactive } from 'vue';
import Widget from './Widget.vue';
import { idle, type Transport, type View } from './widgetTransport';
import { previewPiperVoices } from '../../../dev/piper-voices';
import { changePreviewCompanionChats } from '../../../dev/companion-chats';
import type { CompanionChats } from '../../types';
import type { VoiceProgress, VoiceSetupReport } from '../../voiceSetup';

import { appearancePreference, applyAppearanceTo, systemThemeQuery } from "../../appearancePrefs";

const darkQuery = systemThemeQuery();
const prefs = reactive(appearancePreference.read());
function applyTheme() {
  applyAppearanceTo(document.documentElement, prefs, darkQuery?.matches ?? true);
}
applyTheme();
window.addEventListener('storage', (event) => {
  if (event.key !== null && event.key !== appearancePreference.key) return;
  Object.assign(prefs, appearancePreference.read());
  applyTheme();
});
darkQuery?.addEventListener('change', applyTheme);

// Desktop sets this only for the native macOS Companion window, not browser previews.
const nativePanel = Reflect.get(window, '__dialCompanionPanel') === true;
if (nativePanel) document.documentElement.dataset.companionPanel = '';

const native: Transport = {
  subscribe: async (update) => {
    const updates = new Channel<View>(update);
    await invoke('collab_widget_subscribe', { updates });
    return () => { updates.onmessage = () => {}; };
  },
  changeChat: (generation, change) => invoke('collab_widget_chat_change', { generation, ...change }),
  send: (generation, text, images, live) => invoke('collab_widget_send', { generation, text, images: images?.length ? images : null, ...live }),
  expand: (generation, expanded, remember) => invoke('collab_widget_expand', { generation, expanded, remember: remember ?? false }),
  drag: (generation) => invoke('collab_widget_drag', { generation }),
  focusEditor: nativePanel ? (generation) => invoke('collab_widget_focus_editor', { generation }) : undefined,
  abort: (generation) => invoke('collab_widget_abort', { generation }),
  approve: (generation, approvalId, decision) => invoke('collab_widget_approve', { generation, approvalId, decision }),
  answer: (generation, questionId, choice, text) => invoke('collab_widget_answer', { generation, questionId, choice, text }),
  autonomy: (generation, enabled) => invoke('collab_widget_autonomy', { generation, enabled }),
  draft: (generation, drafting) => invoke('collab_widget_draft', { generation, drafting }),
  research: (generation, topic) => invoke('collab_widget_research', { generation, topic: topic?.trim() || null }),
  open: (generation) => invoke('collab_widget_open', { generation }),
  close: (generation) => invoke('collab_widget_close', { generation }),
  voice: (generation, images, updateOnly) => invoke('collab_widget_voice', { generation, images, updateOnly }),
  ptt: (generation, enabled) => invoke('collab_widget_ptt', { generation, enabled }),
  async voiceSetup(generation, kind, choice, report) {
    const progress = report ? new Channel<VoiceProgress>(report) : undefined;
    try { return await invoke<VoiceSetupReport>('voice_setup', { generation, kind, choice, progress }); }
    finally { if (progress) progress.onmessage = () => {}; }
  },
  models: (generation) => invoke('collab_widget_models', { generation }),
  chooseModel: (generation, provider, modelId) => invoke('collab_widget_choose_model', { generation, provider, modelId }),
  prefs: (generation, speakReplies) => invoke('collab_widget_prefs', { generation, speakReplies }),
  image: (generation, uri) => invoke('collab_widget_image', { generation, uri }),
  openUrl: (generation, url) => invoke('collab_widget_open_url', { generation, url }),
  capture: (generation, mode) => invoke('collab_widget_capture', { generation, mode }),
  point: (generation, x, y) => invoke('collab_widget_point', { generation, x, y }),
  screenChange: (generation, before, after) => invoke('collab_widget_screen_change', { generation, before, after }),
  cancelCapture: (generation) => invoke('collab_widget_cancel_capture', { generation }),
};

// Browser-only dev preview. It never invokes Desktop or sends a real message; it plays a
// scripted turn (thinking, a tool, an approval, streamed text) so every state can be checked.
function preview(): Transport {
  let update: (view: View) => void = () => {};
  // Mirrors Desktop: folding with the widget's own control is remembered across reloads.
  const FOLDED = 'dial.collabPreview.folded';
  let folded = localStorage.getItem(FOLDED) === '1';
  const catalogKey = 'dial.collabPreview.chats';
  const replyKey = (id: string) => `dial.collabPreview.reply:${id}`;
  const catalog: CompanionChats = JSON.parse(localStorage.getItem(catalogKey) ?? 'null') ?? {
    selected: 'primary', chats: [{ id: 'primary', title: 'Companion chat' }, { id: 'notes', title: 'Project notes' }],
  };
  const replyFor = (id: string): View['reply'] => {
    const text = localStorage.getItem(replyKey(id)) ?? (id === 'primary' ? 'Hey! What are we working on?' : null);
    return text === null ? null : [1, text];
  };
  const wakePreview = new URLSearchParams(location.search).get('wake');
  const wakeWord = wakePreview === 'standby' || wakePreview === 'active';
  const wakeLabel = wakePreview === 'active' ? 'Listening for your request…' : 'Wake word standby · say “Hey Dial”';
  let view: View = {
    revision: 1, generation: 1, expanded: !folded, live: wakeWord ? { ...idle, wakeWord } : idle,
    project: 'dial', model: null, speakReplies: false,
    reply: replyFor(catalog.selected), chats: catalog, voice: wakeWord ? wakeLabel : null,
  };
  let currentModel: [string, string] | null = null;
  const voiceFirstRun = new URLSearchParams(location.search).has('voice-setup');
  const voiceReady = { microphone: !voiceFirstRun, speaker: !voiceFirstRun };
  const timers: number[] = [];
  function publish(patch: Partial<View>) {
    view = { ...view, ...patch, revision: view.revision + 1 };
    if (patch.reply && view.chats) localStorage.setItem(replyKey(view.chats.selected), patch.reply[1]);
    update(view);
  }
  function later(ms: number, step: () => void) { timers.push(window.setTimeout(step, ms)); }
  function stopAll() { timers.splice(0).forEach((id) => window.clearTimeout(id)); }
  let pendingAnswer = '';
  let voiceImageIds: string[] = [];
  function stream(answer: string) {
    const words = answer.split(' ');
    words.forEach((_, i) => later(120 * (i + 1), () => publish({ live: { ...idle, working: true, activity: 'Writing…', partial: words.slice(0, i + 1).join(' ') } })));
    later(120 * (words.length + 2), () => {
      publish({ live: { ...idle, image: 'preview-source' }, reply: [view.revision + 1, answer] });
      research();
    });
  }
  // Simulate a worthwhile follow-up from explicit research; this preview makes no model calls.
  function research() {
    const mind = view.mind;
    const next = mind?.tasks.find((task) => task.state === 'queued');
    if (!mind || mind.held || !next || mind.stepsLeft <= 0 || mind.tasks.some((task) => task.state === 'running')) return;
    publish({ mind: { ...mind, tasks: mind.tasks.map((task) => task.id === next.id ? { ...task, state: 'running' } : task), stepsLeft: mind.stepsLeft - 1 } });
    const generation = view.generation;
    window.setTimeout(() => {
      if (view.generation !== generation || !view.mind) return;
      const current = view.mind;
      const followUp = next.goal.startsWith('Research topic: ') && !current.held && !view.live?.working && !view.voice;
      publish({
        ...(followUp ? { reply: [view.revision + 1, `I left a preview note on ${next.goal.slice('Research topic: '.length)} in Research results.`] as View['reply'] } : {}),
        mind: { ...current,
          tasks: current.tasks.filter((task) => task.id !== next.id),
          findings: [{ id: next.id, goal: next.goal, result: `Preview only: report for ${next.goal}. No live research ran.`, failed: false }, ...current.findings].slice(0, 5),
        },
      });
      research();
    }, 1800);
  }
  return {
    subscribe(fn) { update = fn; update(view); return Promise.resolve(() => {}); },
    async changeChat(generation, change) {
      if (generation !== view.generation) throw new Error('The Companion chat changed');
      const catalog = changePreviewCompanionChats(view.chats!, change);
      localStorage.setItem(catalogKey, JSON.stringify(catalog));
      if (catalog.selected === view.chats!.selected) { publish({ chats: catalog }); return; }
      stopAll();
      pendingAnswer = '';
      voiceImageIds = [];
      publish({ chats: catalog, generation: generation + 1, reply: replyFor(catalog.selected), notice: null, live: idle, mind: null, voice: null });
    },
    async send(_generation, text, images) {
      if (view.live?.working || view.voice) throw new Error('Wait for the Companion chat to finish first');
      stopAll();
      const answer = `Preview reply to “${text}”${images?.length ? ` with ${images.length} image(s)` : ''}. This text streams in word by word so the reply area, scrolling and Copy can be checked without a running engine.`;
      publish({ expanded: view.expanded || !folded, live: { ...idle, working: true, activity: 'Thinking…' } });
      later(500, () => publish({ live: { ...idle, working: true, activity: 'Read README.md' } }));
      if (/approve|delete|run/i.test(text)) {
        pendingAnswer = answer;
        later(1000, () => publish({ live: { ...idle, working: true, activity: 'Waiting for your approval', approval: { id: 'preview-1', tool: 'bash', summary: 'rm -rf build/' } } }));
      } else if (/market|idea|plan/i.test(text)) {
        pendingAnswer = 'Got it. I’ll look into where people like that actually hang out and get back to you.';
        publish({ mind: { ...view.mind, tasks: [...(view.mind?.tasks ?? []),
          { id: 11, goal: 'Compare Indie Hackers and r/SaaS posting rules', state: 'queued' },
          { id: 12, goal: 'Find what launch posts did well this month', state: 'queued' },
        ], leads: [
          { id: 1, title: 'Indie Hackers', why: 'Founders who match our audience post build logs there', source: 'https://www.indiehackers.com' },
          { id: 2, title: 'r/SaaS weekly thread', why: 'Self-promotion allowed in one thread', source: null },
        ], proposals: view.mind?.proposals ?? [], findings: view.mind?.findings ?? [], checkInAt: null, held: view.mind?.held ?? false, stepsLeft: 6 } });
        stream('Ugh, yeah, marketing’s rough when there’s no obvious place to start. Who are we trying to reach first?');
        later(120 * 22, () => publish({ live: { ...idle, working: true, activity: 'Waiting for your answer', question: { id: 'preview-q', text: 'Who should we reach first?', options: ['Indie developers', 'Small teams'], answerable: true } } }));
      } else {
        later(1000, () => stream(answer));
      }
    },
    async answer(_generation, _id, choice, text) {
      if (!view.live?.question) throw new Error('That question was already answered');
      publish({ live: { ...idle, working: true, activity: `You said: ${choice ?? text}` } });
      later(600, () => stream(pendingAnswer));
    },
    async autonomy(_generation, enabled) {
      if (view.mind) publish({ mind: { ...view.mind, held: !enabled, stepsLeft: enabled ? 6 : view.mind.stepsLeft } });
      if (enabled) research();
    },
    async research(_generation, topic) {
      const clean = topic?.trim();
      const goal = clean
        ? `Research topic: ${clean}`
        : 'Analyze the project, verify saved memory claims against the codebase, and identify next steps';
      const nowMind = view.mind ?? { tasks: [], leads: [], proposals: [], findings: [], checkInAt: null, held: false, stepsLeft: 6 };
      publish({
        mind: {
          ...nowMind,
          held: false,
          stepsLeft: 6,
          tasks: [...nowMind.tasks, { id: Date.now(), goal, state: 'queued' }],
        },
      });
      research();
    },
    async expand(_generation, expanded, remember) {
      if (remember) {
        folded = !expanded;
        localStorage.setItem(FOLDED, folded ? '1' : '0');
      }
      publish({ expanded });
    },
    async drag() {},
    async abort() { stopAll(); publish({ voice: null, live: idle, notice: [view.revision + 1, 'Stopped.'] }); },
    async approve(_generation, _id, decision) {
      if (decision === 'deny') { publish({ live: idle, reply: [view.revision + 1, 'Understood, I left build/ alone.'] }); return; }
      publish({ live: { ...idle, working: true, activity: 'bash rm -rf build/' } });
      later(600, () => stream(pendingAnswer));
    },
    async open() { publish({ notice: [view.revision + 1, 'Preview: this would open the Companion chat in Dial.'] }); },
    async close() { publish({ notice: [view.revision + 1, 'Preview: this would close the companion.'] }); },
    async voice(_generation, images, updateOnly) {
      if (images) voiceImageIds = images.map(image => image.id);
      if (updateOnly) return;
      if (view.voice) {
        stopAll();
        publish({ voice: null, live: idle });
        return;
      }
      stopAll();
      if (wakeWord) {
        publish({ voice: wakeLabel, live: { ...idle, wakeWord } });
        return;
      }
      publish({ voice: 'Listening', live: { ...idle, utteranceImages: true, working: true, activity: 'Listening' } });
      later(500, () => publish({ live: { ...idle, utteranceImages: true, hearingId: 1, working: true, activity: 'Hearing you…' } }));
      later(1200, () => publish({ voice: 'Thinking', live: { ...idle, utteranceImages: true, working: true, activity: 'Thinking…', transcript: 'What did we decide?', acceptedVoiceImages: voiceImageIds.splice(0) } }));
      later(2800, () => publish({ voice: 'Listening', live: { ...idle, utteranceImages: true, transcript: 'What did we decide?' }, reply: [view.revision + 1, 'Preview reply: let’s keep that plan.'] }));
    },
    async voiceSetup(_generation, kind, choice) {
      if (choice) voiceReady[kind] = true;
      return { ready: voiceReady[kind], options: kind === 'microphone'
        ? [{ id: 'whisper-cpp', label: 'Set up Whisper.cpp' }]
        : [{ id: 'kokoro', label: 'Set up Kokoro (English)' }, ...previewPiperVoices] };
    },
    async models() {
      const defaults = { contextWindow: null, reasoning: false, vision: false, configured: false, local: false, listed: true };
      return { current: currentModel, choices: [
        { ...defaults, provider: 'anthropic', modelId: 'claude-sonnet', label: 'Claude Sonnet', configured: true },
        { ...defaults, provider: 'openai', modelId: 'gpt-5', label: 'GPT-5', reasoning: true },
        { ...defaults, provider: 'mlx', modelId: '/Users/me/.cache/huggingface/hub/models--mlx-community--Qwen3-8B-4bit/snapshots/0f1e2d', label: 'mlx-community/Qwen3-8B-4bit', local: true },
      ] };
    },
    async chooseModel(_generation, provider, modelId) {
      const choice = (await this.models(1)).choices.find((c) => c.provider === provider && c.modelId === modelId);
      currentModel = [provider, modelId];
      publish({ model: choice?.label ?? modelId });
    },
    async prefs(_generation, speakReplies) { publish({ speakReplies }); },
    async image() {
      return {
        url: new URL('../../../src-tauri/icons/128x128@2x.png', import.meta.url).href,
        name: 'dial-preview.png',
        path: 'src-tauri/icons/128x128@2x.png',
      };
    },
    async openUrl(_generation, url) {
      window.open(url, '_blank', 'noopener,noreferrer');
    },
  };
}

const browserPreview = import.meta.env.DEV && new URLSearchParams(location.search).has('preview');
if (isTauri() || import.meta.env.DEV) createApp(Widget, { prefs, transport: isTauri() && !browserPreview ? native : preview() }).mount('#app');
