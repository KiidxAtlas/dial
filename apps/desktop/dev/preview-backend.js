import { appearancePreference } from '../src/appearancePrefs.ts';
import { previewPiperVoices } from './piper-voices.ts';
import { changePreviewCompanionChats } from './companion-chats.ts';
import pkg from '../package.json' with { type: 'json' };
import modelSettings from './model-settings.json' with { type: 'json' };
const { version } = pkg;

// Browser UI preview (`npm run preview:ui`): the real app with a stand-in for the Tauri backend,
// fed the Rust design-preview fixtures (`src-tauri/examples/ui_preview_fixtures.rs`). Not part of
// the app build.
//
//   ?state=session    a turn mid-run, waiting on an approval (the default)
//   ?state=idle       the same conversation, finished
//   ?state=approvals  three requests waiting at once
//   ?state=reusable   an approval that can be remembered for the project or session
//   ?state=long       long project, session and file names
//   ?state=offline    the engine could not start
//   ?state=empty      a new session
//   ?state=question   the agent asking a question
//   ?state=demo       every kind of row, outcome and card, all expanded (`&expand=0` to fold)
//                     `&prompts` adds its docked approval and question, which cover the transcript
//                     `&settled` drops the running turn, showing what appears once idle
//   ?state=companion  the idle conversation as the Companion chat, with seeded memory, research and work
//   &theme=light|dark  the theme (otherwise the system's)
//   &turns=N           repeat the conversation until it has N turns, for speed work
//   &sessions=N        N sessions in the sidebar
//   &feedback          open the post-update feedback popup (`&feedback=manual` for the Settings copy)
//   &check            outline anything that runs past the edge of its pane (see __uiCheck)
//
// `__preview.stream(ms, chars)` streams an answer as the engine does (one patch per frame) and
// resolves to the frame times it measured.
//
// In the console, `__preview.snap` is the snapshot on screen; assign a changed copy to publish it.
export async function startPreview() {
  document.title = 'Dial UI preview';
  const params = new URLSearchParams(location.search);
  const state = params.get('state') || 'session';
  const base = ['empty', 'question', 'demo'].includes(state) ? state : 'session';
  const response = await fetch(`/.tmp/ui-preview/${base}.json`);
  if (!response.ok || !response.headers.get('content-type')?.includes('application/json')) {
    throw new Error('No UI preview fixtures. Run npm run preview:ui -- --fixtures, then reload.');
  }
  let snap = await response.json();
  if (state === 'demo' && !params.has('prompts')) Object.assign(snap, { approvals: [], question: null });
  if (state === 'demo' && params.has('settled')) {
    snap.entries = snap.entries.slice(0, snap.entries.findLastIndex((e) => e.kind === 'user'));
    snap.turnRunning = false;
  }
  snap.connection = { state: 'live', model: 'claude-sonnet-4-5', engineVersion: 'preview' };
  snap.engineId ??= 1;
  // Training fixtures supplement the real preview inventory on the same snapshot channel.
  snap.models ??= [];
  for (const format of ['mlx', 'gguf']) {
    snap.models.push({ provider: 'mlx', modelId: `demo/${format}`, label: `Example chat · ${format.toUpperCase()}`, local: true });
  }
  const LONG = 'a-really-long-project-name-that-keeps-going-for-overflow-testing';
  const variants = {
    idle(s) {
      s.turnRunning = false;
      s.approvals = [];
      for (const e of s.entries) if (e.state === 'running') Object.assign(e, { state: 'succeeded', progress: null });
    },
    approvals(s) {
      s.approvals = [
        ...s.approvals,
        { approvalId: 'preview-2', tool: 'write_file', summary: 'src/server/limiter.rs\n+ 42 lines' },
        { approvalId: 'preview-3', tool: 'bash', summary: 'cargo test -p server limiter -- --nocapture' },
      ];
    },
    reusable(s) {
      s.approvals = [{ approvalId: 'preview-reusable', tool: 'write', summary: 'src/server/limiter.rs\n+ 42 lines',
        preview: { session: 'Every write call, with any arguments and paths.', project: 'Every write call, with any arguments and paths.', unavailableReason: null } }];
    },
    long(s) {
      s.title = 'Investigate why the rate limiter rejects bursts from authenticated clients behind the corporate proxy';
      s.workspace = { root: `/Users/demo/code/${LONG}`, display: `~/code/${LONG}`, name: LONG };
      for (const session of s.sessions) session.title += ' — with a much longer title than usual to test truncation';
    },
    companion(s) {
      variants.idle(s);
      Object.assign(s, { title: 'Companion chat', collabSessionId: s.sessionId, collabMind: companionMind() });
    },
    offline(s) {
      s.turnRunning = false;
      s.approvals = [];
      s.connection = { state: 'failed', problem: 'other', error: 'dial rpc exited with status 1: address already in use' };
    },
  };
  for (const [name, apply] of Object.entries(variants)) {
    if (name === state) apply(snap);
  }
  const canSend = () => snap.connection.state === 'live' && !snap.turnRunning;
  snap.canSend = canSend();
  // Stress sizes: the fixture's first turn repeated, with distinct keys and a little varied text.
  const turns = Number(params.get('turns')) || 0;
  if (turns > 0 && snap.entries?.length) {
    const second = snap.entries.findIndex((e, i) => i > 0 && e.kind === 'user');
    const first = snap.entries.slice(0, second < 0 ? snap.entries.length : second);
    const rest = snap.entries.slice(first.length);
    const copies = [];
    for (let n = 0; n < turns; n++) {
      for (const e of first) {
        const copy = { ...e };
        if (copy.key) copy.key = `${copy.key}:${n}`;
        if (copy.kind === 'user') copy.text = `${n + 1}. ${copy.text}`;
        copies.push(copy);
      }
    }
    snap.entries = [...copies, ...rest];
  }
  // The status lines an engine prints at the start of a turn (`&notices=1`), as a real session shows them.
  if (params.get('notices') && snap.entries?.length) {
    const at = snap.entries.findIndex((e) => e.kind === 'user') + 1;
    const status = (message) => ({ kind: 'notice', message, lane: null, noticeKind: null });
    snap.entries.splice(at, 0,
      status('Active runtime limits: model=openrouter/anthropic/claude-sonnet-4, context_window=200000, max_output_tokens=32000, max_steps=200.'),
      status('Workspace VCS: [{"branch":"main...origin/main","repo":"dial-desktop","tracked_dirty":121,"untracked":3,"vcs":"git"},{"branch":"main...origin/main","repo":"dial-engine","tracked_dirty":493,"untracked":2,"vcs":"git"}]'),
      status('Client context: voice=false, panel=true, file=false, browser=true'),
      status('1 other Dial session(s) active in this checkout. /peers lists scopes and messaging ids.'),
      status('About 92% of the context budget is used before automatic compaction.'),
      status('Context compacted · 42k tokens freed'),
    );
  }
  const many = Number(params.get('sessions')) || 0;
  for (let n = snap.sessions.length; n < many; n++) {
    snap.sessions.push({ ...snap.sessions[snap.sessions.length - 1], id: `preview-many-${n}`, title: `Earlier session ${n}: ${['fix the build', 'review the parser', 'draft release notes'][n % 3]}`, meta: `Oct ${1 + (n % 28)} · ${5 + (n % 40)} messages`, pinned: false, selected: false });
  }
  snap.sessions.push({ id: 'briefing-run', title: 'Morning briefing', selected: false, empty: false, meta: 'Today' });
  // The session on screen carries the same state in the sidebar's list, as the engine reports it.
  for (const session of snap.sessions ?? []) {
    if (!session.selected) continue;
    session.running = !!snap.turnRunning;
    session.waiting = (snap.approvals?.length ?? 0) > 0 || !!snap.question;
  }

  const theme = params.get('theme');
  if (theme === 'light' || theme === 'dark') {
    appearancePreference.write({ ...appearancePreference.read(), theme });
  }
  //   &palette=rust|midnight|…  a colour theme (PALETTES in appearancePrefs.ts)
  const palette = params.get('palette');
  if (palette) appearancePreference.write({ ...appearancePreference.read(), palette });

  let seq = 1;
  const callbacks = new Map();
  let nextCallback = 1;
  const listeners = {};
  const emit = (event, payload) => (listeners[event] || []).forEach((id) => callbacks.get(id)?.({ event, id: 0, payload }));
  const terminals = new Map();
  let nextTerminal = 1;
  const publish = () => emit('snapshot', { seq: ++seq, base: seq - 1, full: JSON.parse(JSON.stringify(snap)) });
  /** Changes made during a turn wait for it, and show in `pendingChanges`, as in the app. */
  let waiting = [];
  const showWaiting = () => {
    const pendingChanges = { model: null, thinking: null, preset: null, changes: [] };
    for (const { cmd, args } of waiting) {
      if (cmd === 'set_model') Object.assign(pendingChanges, { model: { provider: args.provider, modelId: args.modelId }, thinking: args.thinking ?? null });
      else if (cmd === 'set_thinking') pendingChanges.thinking = args.level;
      else if (cmd === 'apply_model_preset') pendingChanges.preset = args.name;
      else pendingChanges.changes.push({ method: args.method, params: args.params });
    }
    patch({ pendingChanges: waiting.length ? pendingChanges : null });
  };
  const sameChange = (a, b) => a.cmd === b.cmd && (a.cmd !== 'change_session' || (a.args.method === b.args.method &&
    (['plan', 'restart_model'].includes(a.args.method) || ['mode', 'signal', 'path', 'index'].some(k => a.args.params[k] !== undefined && a.args.params[k] === b.args.params[k]))));
  const applyChange = ({ cmd, args }) => {
    if (cmd === 'set_thinking' && snap.model) patch({ model: { ...snap.model, thinking: args.level === 'default' ? null : args.level } });
    if (cmd === 'set_model') {
      const option = snap.models.find(m => m.provider === args.provider && m.modelId === args.modelId);
      patch({ model: { ...snap.model, ...option, provider: args.provider, modelId: args.modelId, label: option?.label ?? args.modelId, thinking: args.thinking ?? null,
        levels: option?.thinkingLevels ?? [], thinkingSettable: !!option?.thinkingLevels?.length, defaultThinking: option?.defaultThinking ?? null } });
    }
    if (cmd !== 'change_session') return true;
    const { cancel: _, ...call } = args;
    return Promise.resolve(window.__dialDevInternals.invoke('engine_call', call)).then(() => true);
  };
  const changeAfterTurn = (cmd, args) => {
    const next = { cmd, args };
    if (!snap.turnRunning) return applyChange(next);
    const replaced = waiting.filter(w => sameChange(next, w) || (cmd === 'set_model' && w.cmd === 'set_thinking'));
    waiting = waiting.filter(w => !replaced.includes(w));
    for (const w of replaced) w.resolve(false);
    const done = new Promise((resolve, reject) => Object.assign(next, { resolve, reject }));
    waiting.push(next);
    showWaiting();
    return done;
  };
  const applyWaiting = () => {
    const ready = waiting;
    waiting = [];
    if (!ready.length) return;
    for (const w of ready) Promise.resolve().then(() => applyChange(w)).then(w.resolve, w.reject);
    showWaiting();
  };
  /** Send only what changed, as the app does while text streams. */
  const patch = (change) => {
    const { entriesFrom, entriesTail, entriesUpdates, ...fields } = change;
    Object.assign(snap, fields);
    if (entriesFrom !== undefined) snap.entries = snap.entries.slice(0, entriesFrom).concat(entriesTail ?? []);
    if (entriesUpdates?.length) {
      snap.entries = snap.entries.slice();
      for (const [index, entry] of entriesUpdates) snap.entries[index] = entry;
    }
    if ('turnRunning' in change || 'connection' in change) change.canSend = snap.canSend = canSend();
    emit('snapshot', { seq: ++seq, base: seq - 1, patch: JSON.parse(JSON.stringify(change)) });
    if (change.turnRunning === false) applyWaiting();
  };
  /** Stream a Markdown answer for `ms`, `chars` per frame; resolves to the frame times seen. */
  const stream = (ms = 3000, chars = 24) => new Promise((done) => {
    const source = 'The limiter keeps one **token bucket** per client key. Each request takes a token; an empty bucket answers `429` with `Retry-After`.\n\n- Buckets refill at the configured rate\n- Idle buckets are dropped after ten minutes\n\n```rust\nfn take(&mut self, now: Instant) -> bool {\n    self.refill(now);\n    if self.tokens >= 1.0 { self.tokens -= 1.0; true } else { false }\n}\n```\n\n';
    const at = snap.entries.length;
    const frames = [];
    let text = '', last = performance.now();
    const start = last;
    patch({ turnRunning: true, entriesFrom: at, entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming: true, abandoned: false }] });
    const step = (now) => {
      frames.push(now - last);
      last = now;
      const finished = now - start >= ms;
      text += source.repeat(40).slice(text.length, text.length + chars);
      patch({ turnRunning: !finished, entriesFrom: at, entriesTail: [{ kind: 'assistant', text, reasoning: '', streaming: !finished, abandoned: false }] });
      if (finished) done(frames.slice(1));
      else requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
  });
  // Model the native tab state, not page content, for the UI-only preview.
  let lastTab = 1, activeTab = 1;
  const blankTab = id => ({ id, title: '', url: 'about:blank' });
  const tabs = [blankTab(1)];
  const browserState = () => ({ ...tabs.find(t => t.id === activeTab), activeTab, tabs: tabs.map(t => ({ ...t })), loading: false });
  const recent = [
    { root: '/Users/demo/code/site', name: 'site', display: '~/code/site' },
    { root: `/Users/demo/code/${LONG}`, name: LONG, display: `~/code/${LONG}` },
  ];
  window.__preview = { get snap() { return snap; }, set snap(value) { snap = value; publish(); }, publish, patch, stream, emit, calls: [] };
  let collabRoot = null;
  const collabId = root => `preview-collab:${root}`;
  const collabKey = root => `dial.preview.collab:${root}`;
  // Test harnesses stub `window` without storage or events; the preview then just forgets.
  const store = typeof sessionStorage === 'undefined' ? null : sessionStorage;
  const defaultChats = (root, id = collabId(root)) => ({ selected: id, chats: [{ id, title: 'Companion chat' }] });
  const catalogKey = root => `${collabKey(root)}:chats`;
  const entriesKey = id => `dial.preview.collab-entries:${id}`;
  const resetMindKey = root => `${collabKey(root)}:reset-mind`;
  const wakeWordKey = 'dial.preview.companion-wake-word';
  const emptyMind = () => ({ notes: [], episodes: [], leads: [], proposals: [], tasks: [], findings: [], delegations: [], delegationNotice: null, held: false, stepsLeft: 6, checkInAt: null });
  const minds = new Map();
  const transcripts = new Map();
  const savedCatalog = root => JSON.parse(store?.getItem(catalogKey(root)) ?? 'null');
  const saveCollab = () => {
    const root = snap.workspace?.root;
    if (!root || !snap.collabChats || snap.sessionId !== snap.collabSessionId) return;
    const id = snap.collabChats.selected;
    store?.setItem(catalogKey(root), JSON.stringify(snap.collabChats));
    store?.setItem(entriesKey(id), JSON.stringify(snap.entries));
    transcripts.set(id, snap.entries);
    minds.set(id, snap.collabMind);
  };
  const chatFields = (root, catalog) => {
    const id = catalog.selected;
    const primary = id === catalog.chats[0]?.id && !store?.getItem(resetMindKey(root));
    return {
      title: catalog.chats.find(chat => chat.id === id).title,
      collabChats: catalog, sessionId: id, collabSessionId: id,
      collabSessions: [...new Set([...(snap.collabSessions ?? []), ...catalog.chats.map(chat => chat.id)])],
      entries: transcripts.get(id) ?? JSON.parse(store?.getItem(entriesKey(id)) ?? '[]'),
      collabMind: minds.get(id) ?? (primary ? companionMind() : emptyMind()),
      settingsPage: null, sessions: snap.sessions.map(row => ({ ...row, selected: false })),
      approvals: [], question: null, plan: [], turnRunning: false, historyLoading: false,
    };
  };
  window.addEventListener?.('pagehide', saveCollab);
  if (snap.workspace) {
    const root = snap.workspace.root;
    const saved = savedCatalog(root);
    if (state === 'companion') {
      const catalog = saved ?? defaultChats(root, snap.sessionId);
      if (!saved) {
        catalog.chats.push({ id: `preview-companion-notes:${root}`, title: 'Project notes' });
        transcripts.set(catalog.selected, snap.entries);
      }
      Object.assign(snap, chatFields(root, catalog));
    } else {
      snap.collabChats = saved ?? defaultChats(root);
      snap.collabSessionId = snap.collabChats.selected;
    }
  }
  const ready = (capabilities, evidence = 'probe') => ({ state: 'ready', evidence, capabilities });
  const setup = detail => ({ state: 'needs_setup', evidence: 'runtime', detail });
  const unknown = detail => ({ state: 'unverified', evidence: 'metadata', detail });
  const row = (provider, provider_label, model_id, label, role_readiness, extra = {}) => ({
    provider, provider_label, model_id, label, role_readiness, sources: ['listing'], thinking_levels: [], ...extra,
  });
  const inventory = [
    row('anthropic', 'Anthropic', 'claude-sonnet-4-5', 'Claude Sonnet 4.5', {
      chat: ready({ vision: true, tools: true }), decision: unknown('The chat route has not been tested with a typed choice.'),
    }, { sources: ['main'], thinking_levels: ['high'], current: true }),
    row('mlx', 'Downloaded', 'local-chat.gguf', 'Local chat GGUF', { chat: setup('Install a compatible chat runtime for this checkpoint.') }, { sources: ['local'] }),
    row('ollama', 'Ollama', 'local-chat:latest', 'Local chat endpoint', { chat: unknown('The server listed the model but has not returned a chat completion to Dial.') }),
    row('openai', 'OpenAI', 'gpt-image-1', 'GPT Image', { image: ready({ text_to_image: true, image_edit: true }, 'declared') }),
    row('mflux', 'Downloaded', 'flux-local', 'Flux checkpoint', { image: setup('This pipeline is missing its text encoder and VAE.') }),
    row('image-server', 'Image endpoint', 'illustrator', 'Illustrator', { image: { state: 'unverified', reason_code: 'image_probe_required' } }, { image_selectable: true }),
    row('ollama', 'Ollama', 'embeddinggemma:latest', 'EmbeddingGemma', { embedding: ready({ dimension: 768 }) }, { current: true }),
    row('mlx', 'Downloaded', 'bge-m3.gguf', 'BGE-M3 GGUF', { embedding: setup('An embedding-capable runner is required to open this downloaded GGUF checkpoint.') }, { sources: ['local'] }),
    row('custom:vectors', 'Vectors endpoint', 'vector-model', 'Vector model', { embedding: unknown('Listed embedding model.') }, { kind: 'embedding' }),
    row('laya', 'Laya', 'laya-local', 'Laya', { decision: setup('Install the Laya adapter and configure its checkpoint.') }, { decision_service: true }),
    row('typesafe', 'TypeSafe', 'shared-choices', 'TypeSafe', { decision: ready({ shared_judgment: true, active_message_steering: false }) }, { decision_service: true }),
  ];
  if (params.has('companion-routes')) {
    // The same ID via different providers, plus two endpoints on the same provider.
    for (const [provider, route_id, base_url, account_id] of [
      ['chatgpt', 'test-account', 'https://chatgpt.example/v1', 'test-workspace'],
      ['relay', 'relay-primary', 'https://primary.example/v1', null],
      ['relay', 'relay-secondary', 'https://secondary.example/v1', null],
    ]) {
      if (!snap.models.some(m => m.provider === provider && m.modelId === 'shared-chat')) {
        snap.models.push({ provider, modelId: 'shared-chat', label: 'Shared Chat', listed: true, reasoning: true });
      }
      inventory.push(row(provider, provider, 'shared-chat', 'Shared Chat', {
        chat: route_id === 'relay-secondary' ? unknown('This route has not been checked.') : ready({ tools: true }),
      }, { route_id, base_url, account_id, thinking_levels: ['low', 'high'] }));
    }
  }
  const globalSettings = new Map();
  const installedPiper = new Set();
  const projectSettings = new Map();
  if (params.has('companion-routes')) globalSettings.set('model_roles.companion', { model: 'shared-chat' });
  let settingsRevision = 0;
  let capturePaused = false;
  let micTesting = false;
  const previewSchedules = [{ id: 'briefing', prompt: 'Read my email and tell me the important ones, then the top news for today.', at: ['08:00'], days: ['mon', 'tue', 'wed', 'thu', 'fri'], approval: 'readonly', allow: [] }];
  let routinesRunning = true;
  function projectLayer() {
    const root = snap.workspace.root;
    if (!projectSettings.has(root)) projectSettings.set(root, new Map());
    return projectSettings.get(root);
  }
  // Model the Engine's recursive table merge and report ownership of each effective leaf.
  function providerSettings(project) {
    const providers = {}, memberSources = {}, leafSources = {};
    function merge(target, table, prefix, scope) {
      for (const [key, value] of Object.entries(table)) {
        const path = `${prefix}.${key}`;
        if (value && typeof value === 'object' && !Array.isArray(value) && Object.keys(value).length) {
          const child = Object.hasOwn(target, key) ? target[key] : undefined;
          Object.defineProperty(target, key, { value: child && typeof child === 'object' && !Array.isArray(child) ? child : {}, enumerable: true, configurable: true, writable: true });
          merge(target[key], value, path, scope);
        } else {
          Object.defineProperty(target, key, { value, enumerable: true, configurable: true, writable: true });
          leafSources[path] = scope;
        }
      }
    }
    for (const [scope, layer] of [['global', globalSettings], ['project', project]]) {
      for (const [key, value] of layer) {
        if (!key.startsWith('providers.')) continue;
        const [id, ...fields] = key.slice('providers.'.length).split('.');
        if (!Object.hasOwn(providers, id)) Object.defineProperty(providers, id, { value: {}, enumerable: true });
        merge(providers[id], fields.reduceRight((child, field) => ({ [field]: child }), value), id, scope);
        Object.defineProperty(memberSources, id, { value: scope, enumerable: true, configurable: true });
      }
    }
    return { providers, memberSources, leafSources };
  }
  // A few editable rows across the engine's tabs. The preview keeps both layers in memory.
  function buildSettingsPage() {
    const project = projectLayer();
    const { providers, memberSources, leafSources } = providerSettings(project);
    const row = (key, label, tab, section, initial, def, control = { type: 'toggle' }, restart = false) => {
      const source = project.has(key) ? 'project' : globalSettings.has(key) ? 'global' : undefined;
      const value = source === 'project' ? project.get(key) : source === 'global' ? globalSettings.get(key)
        : project.has(`reset:${key}`) || globalSettings.has(`reset:${key}`) ? def : initial;
      return { key, label, description: `Preview of ${label.toLowerCase()}.`, tab, section, control, value,
        default: def, modified: value !== def, redacted: false, restart, source };
    };
    const pick = (...values) => ({ type: 'select', options: values.map((value) => ({ value, label: value })) });
    return {
      savedRevision: ++settingsRevision,
      tabs: ['Common', 'Appearance', 'Keys', 'Model', 'Connections', 'Safety', 'Tools', 'Memory', 'Learning', 'Voice', 'Experimental', 'Advanced'],
      settings: [
        row('ui.show_turn_stats', 'Show turn stats', 'Common', 'Common', true, true),
        row('ui.show_thinking', 'Show reasoning', 'Appearance', 'Transcript', false, true),
        row('replay.enabled', 'Screen replay', 'Appearance', 'Screen replay', false, false),
        row('replay.audio', 'Replay sound', 'Appearance', 'Screen replay', false, false),
        row('replay.microphone', 'Replay microphone', 'Appearance', 'Screen replay', false, false),
        { ...row('voice.live.barge_in', 'Talk over replies', 'Appearance', 'Live voice', true, true),
          description: "Stop Companion's speech when you start talking. Restart voice mode after changing this setting." },
        { ...row('voice.live.instructions', 'Live voice instructions', 'Appearance', 'Live voice', '', '',
          { type: 'text', hint: 'plain', suggestions: [] }),
          description: 'Guide how Companion responds in live voice. Leave blank for the built-in spoken style. Restart voice mode after editing.' },
        row('input.enter_while_busy', 'Enter while Dial works', 'Keys', 'Input', 'queue', 'queue', pick('queue', 'steer')),
        row('thinking_auto', 'Auto thinking', 'Model', 'Requests', true, false),
        row('context_window', 'Context window', 'Model', 'Requests', 'auto', 'auto', { type: 'number', auto: true, min: 1024, max: 200000, step: 1024, integer: true }),
        // Deliberately filed under Model to exercise Desktop’s grouping with older schemas.
        row('compaction.enabled', 'Automatic compaction', 'Model', 'Compaction', true, true),
        row('compaction.threshold_percent', 'Percentage trigger', 'Model', 'Compaction', 'auto', 'auto',
          { type: 'number', auto: true, min: 0.000001, max: 100, step: 5, integer: false }),
        row('compaction.threshold_tokens', 'Fixed token trigger', 'Model', 'Compaction', 'auto', 'auto',
          { type: 'number', auto: true, min: 1, max: Number.MAX_SAFE_INTEGER, step: 1024, integer: true }),
        row('compaction.keep_recent_tokens', 'Recent history tokens', 'Model', 'Compaction', 20000, 20000,
          { type: 'number', min: 0, max: 4294967295, step: 1024, integer: true }),
        row('compaction.idle_enabled', 'Idle compaction', 'Model', 'Compaction', false, false),
        row('compaction.strategy', 'Compaction strategy', 'Model', 'Compaction', 'context-full', 'context-full', pick('context-full', 'off')),
        row('mcp_settings.autostart', 'Start MCP servers with a session', 'Connections', 'MCP', true, true, undefined, true),
        { ...row('providers', 'Providers', 'Connections', 'Providers', providers, null, { type: 'table' }),
          source: Object.values(memberSources).includes('project') ? 'project' : Object.keys(memberSources).length ? 'global' : undefined,
          memberSources, leafSources },
        row('approval', 'Ask before acting', 'Safety', 'Approvals', 'ask', 'ask', pick('readonly', 'ask', 'write', 'auto')),
        row('sandbox.mode', 'Sandbox', 'Safety', 'Sandbox', 'dev', 'off', pick('off', 'dev', 'strict')),
        row('web.search_provider', 'Web search', 'Tools', 'Web', 'auto', 'auto', pick('auto', 'brave', 'duckduckgo')),
        row('memory.enabled', 'Remember facts across sessions', 'Memory', 'Memory', true, true),
        row('memory.auto_recall', 'Recall facts automatically', 'Memory', 'Memory', false, true),
        row('learning.enabled', 'Learn from sessions', 'Learning', 'Learning', false, false),
        row('voice.tts.backend', 'Speech program', 'Voice', 'Read-aloud', 'auto', 'auto', { type: 'select', options: [
          { value: 'auto', label: 'Automatic' }, { value: 'piper', label: 'Piper' }, { value: 'kokoro', label: 'Kokoro' },
        ] }),
        row('voice.tts.volume', 'Speech volume', 'Voice', 'Read-aloud', 100, 100,
          { type: 'number', auto: false, min: 0, max: 100, step: 5, integer: true, unit: '%' }),
        row('voice.stt.input_device', 'Microphone', 'Voice', 'Microphone', '', '',
          { type: 'text', hint: 'microphone', suggestions: [] }),
        row('voice.stt.input_volume', 'Input volume (%)', 'Voice', 'Microphone', 100, 100,
          { type: 'number', auto: false, min: 10, max: 200, step: 10, integer: true, unit: '%' }),
        row('voice.stt.input_sensitivity', 'Input sensitivity (%)', 'Voice', 'Microphone', 50, 50,
          { type: 'number', auto: false, min: 0, max: 100, step: 5, integer: true, unit: '%' }),
        row('voice.stt.noise_suppression', 'Noise suppression', 'Voice', 'Microphone', false, false),
        row('experimental.workers', 'Background workers', 'Experimental', 'Experimental', true, false),
        row('runtime.threads', 'Runtime threads', 'Advanced', 'Runtime', 'auto', 'auto', pick('auto', '4', '8')),
      ],
    };
  }
  snap.settingsPage = null;
  function refreshSettings() {
    const page = buildSettingsPage();
    patch({ settingsPage: page });
    return page.savedRevision;
  }
  function checkDestination(args) {
    if (!snap.workspace || args.workspaceRoot !== snap.workspace.root ||
        (args.expectSession?.sessionId ?? null) !== (snap.sessionId ?? null) ||
        args.expectSession?.engineId !== snap.engineId) {
      throw { code: 'scope_changed', message: 'The active session changed' };
    }
  }
  let typeSaveIn = 'app';
  window.__dialDevInternals = {
    metadata: { currentWindow: { label: 'main' }, currentWebview: { windowLabel: 'main', label: 'main' } },
    transformCallback(callback) { const id = nextCallback++; callbacks.set(id, callback); return id; },
    unregisterCallback(id) { callbacks.delete(id); },
    convertFileSrc(path) { return path; },
    async invoke(cmd, args) {
      window.__preview.calls.push(cmd);
      // Where new Types are saved (TypeSettings); the native app answers with the saved location.
      if (cmd === 'types_location' || cmd === 'types_set_location') {
        if (cmd === 'types_set_location') typeSaveIn = args.saveIn;
        return { saveIn: typeSaveIn, project: snap.workspace?.root ?? null };
      }
      if (['scheduler_status', 'scheduler_start', 'scheduler_stop'].includes(cmd)) {
        if (cmd !== 'scheduler_status') routinesRunning = cmd === 'scheduler_start';
        return { root: args.workspaceRoot, phase: routinesRunning ? 'running' : 'stopped', background: routinesRunning,
          pid: null, startedAtMs: null, restarts: 0, retryAtMs: null, lastExit: null, message: null, log: [] };
      }
      if (cmd === 'delete_sessions' && args.confirmRemoval) return args.sessionIds.map(id => window.__preview.deleteErrors?.[id] ?? null);
      if (cmd === 'plugin:app|version') return version;
      if (cmd === 'plugin:dialog|open') return window.__preview.settingsFile?.input ? '/preview/import-settings.json' : null;
      if (cmd === 'plugin:dialog|save') {
        if (args.options?.title?.startsWith('Export chat as ')) return args.options.defaultPath;
        return window.__preview.settingsFile ? '/preview/export-settings.json' : null;
      }
      if (cmd === 'settings_file_read' && args.path === '/preview/import-settings.json') return window.__preview.settingsFile.input;
      if (cmd === 'settings_file_write' && args.path === '/preview/export-settings.json') {
        window.__preview.settingsFile.output = args.text;
        return;
      }
      if (cmd === 'plugin:event|listen') { (listeners[args.event] ||= []).push(args.handler); return args.handler; }
      if (cmd === 'plugin:event|unlisten') return null;
      if (cmd === 'snapshot') return { seq, snapshot: JSON.parse(JSON.stringify(snap)) };
      if (cmd === 'collab_status' || cmd === 'collab_set') {
        if (args.workspaceRoot !== snap.workspace?.root) throw new Error('The project changed');
        if (cmd === 'collab_set') collabRoot = args.enabled ? args.workspaceRoot : null;
        return collabRoot === args.workspaceRoot;
      }
      if (cmd === 'companion_wake_word') return store?.getItem(wakeWordKey) === '1';
      if (cmd === 'set_companion_wake_word') {
        store?.setItem(wakeWordKey, args.enabled ? '1' : '0');
        return !!args.enabled;
      }
      if (cmd === 'collab_open_chat' || cmd === 'collab_chat_change') {
        const root = args.workspaceRoot;
        if (root !== snap.workspace?.root) throw new Error('The project changed');
        const before = snap.collabChats ?? savedCatalog(root) ?? defaultChats(root);
        const catalog = cmd === 'collab_chat_change' ? changePreviewCompanionChats(before, args) : before;
        const active = snap.sessionId === snap.collabSessionId;
        if (cmd === 'collab_chat_change' && before.selected === catalog.selected) {
          patch({ collabChats: catalog, ...(active ? { title: catalog.chats.find(chat => chat.id === catalog.selected).title } : {}) });
        } else if (active && snap.sessionId === catalog.selected) {
          return null;
        } else {
          saveCollab();
          settingsRevision = 0;
          patch({ ...chatFields(root, catalog), engineId: snap.engineId + 1 });
        }
        store?.setItem(catalogKey(root), JSON.stringify(catalog));
        saveCollab();
        return null;
      }
      if (cmd === 'collab_reset') {
        if (args.workspaceRoot !== snap.workspace?.root) throw new Error('The project changed');
        const selected = snap.collabSessionId != null && snap.sessionId === snap.collabSessionId;
        if (args.scope === 'transcript' && (!selected || args.sessionId !== snap.sessionId)) throw new Error('The Companion chat changed');
        const root = args.workspaceRoot;
        const id = snap.collabChats?.selected;
        if (args.scope === 'all') store?.setItem(resetMindKey(root), '1');
        if (id) {
          transcripts.delete(id);
          minds.delete(id);
          store?.removeItem(entriesKey(id));
        }
        patch({
          ...(selected ? { engineId: snap.engineId + 1, entries: [], plan: [], approvals: [], question: null } : {}),
          ...(args.scope === 'all' && selected ? { collabMind: emptyMind() } : {}),
        });
        saveCollab();
        return null;
      }
      if (cmd === 'browser_local_servers') return window.__localServers ?? [];
      if (cmd === 'browser_stop_server') {
        if (window.__stopServerError) throw window.__stopServerError;
        window.__localServers = window.__localServers.filter(s => s.port !== args.port || s.stop?.pid !== args.id.pid);
        return null;
      }
      if (cmd === 'browser_state') return browserState();
      if (cmd === 'browser_tab' || cmd === 'browser_show') {
        if (args.action === 'new') tabs.push(blankTab(activeTab = ++lastTab));
        else if (args.action === 'select') activeTab = args.id;
        else if (args.action === 'close') {
          const index = tabs.findIndex(t => t.id === args.id);
          if (index >= 0) tabs.splice(index, 1);
          if (!tabs.length) tabs.push(blankTab(++lastTab));
          if (activeTab === args.id) activeTab = tabs[Math.min(index, tabs.length - 1)].id;
        } else if (args.url) tabs.find(t => t.id === activeTab).url = args.url;
        if (args.action || args.url) emit('browser', browserState());
        return browserState();
      }
      // Synthetic journals hold no searchable messages; answer like an engine with no matches.
      if (cmd === 'search_transcripts') return { hits: [], has_more: false };
      if (cmd === 'browser_load') {
        tabs.find(t => t.id === activeTab).url = args.url;
        emit('browser', browserState());
        return browserState();
      }
      if (cmd === 'recent_workspaces') return recent;
      if (cmd === 'terminal_open') {
        const id = nextTerminal++;
        const callback = Number(args.output.toJSON().split(':')[1]);
        let index = 0;
        const send = (event) => callbacks.get(callback)?.({ index: index++, ...event });
        const write = (data) => send({ message: { kind: 'data', id, data } });
        terminals.set(id, { write, end: () => send({ end: true }) });
        write('Dial preview terminal\r\n$ ');
        return id;
      }
      if (cmd === 'terminal_write') { terminals.get(args.id)?.write(args.data.replace(/\r/g, '\r\n$ ')); return null; }
      if (cmd === 'terminal_resize') return null;
      if (cmd === 'terminal_close') {
        terminals.get(args.id)?.end();
        terminals.delete(args.id);
        return null;
      }
      if (cmd === 'board_usb_devices') return [
        { product: 'Pixel', kind: 'Android device', usb_id: '18d1:4ee2', location: '1:2', functions: ['Android debugging (ADB)', 'Imaging / media transfer'], speed: '480 Mb/s', interfaces: ['#0: 06/01/01', '#1: ff/42/01'] },
        { product: 'Travel drive', kind: 'Mass storage', usb_id: '1234:5678', location: '1:3', functions: ['Mass storage'], speed: '5 Gb/s', interfaces: ['#0: 08/06/50'] },
        { product: 'iPad', kind: 'iPad', usb_id: '05ac:12a8', location: '1:4', functions: [], speed: null, interfaces: [] },
      ];
      if (cmd === 'on_battery') return window.__preview?.onBattery ?? false;
      if (cmd === 'board_android_battery') return { percent: 76, usb_powered: true, temperature_c: 24.8, voltage_mv: 4050 };
      if (cmd === 'board_apple_info') return { model: 'iPad13,4', os_version: '18.1' };
      if (cmd === 'board_ports') return [
        { path: '/dev/cu.usbmodem-demo', transport: 'usb', product: 'Demo sensor', manufacturer: 'Demo Labs', serial_number: 'DEMO0001', usb_id: '2e8a:0005', kind: 'Raspberry Pi RP2040/RP2350', hint: 'Often MicroPython or CircuitPython: open the console and press Enter (or Ctrl-C) for a >>> prompt.' },
        { path: '/dev/cu.usbmodem2101', transport: 'usb', product: 'USB JTAG/serial debug unit', manufacturer: 'Espressif', serial_number: 'DEMO:C6', usb_id: '303a:1001', kind: 'Espressif ESP32 (native USB)', hint: 'Shows the boot log and app output; MicroPython builds give a >>> prompt.' },
        { path: '/dev/cu.usbmodemflip_Demo1', transport: 'usb', product: 'Flipper Demo', manufacturer: 'Flipper Devices Inc.', serial_number: 'flip_Demo', usb_id: '0483:5740', kind: 'Flipper Zero', hint: 'Has a command line: open the console, press Enter, then type help.' },
        { path: '/dev/cu.Bluetooth-Incoming-Port', transport: 'bluetooth', product: null, manufacturer: null, serial_number: null, usb_id: null, kind: null, hint: null },
      ];
      if (cmd === 'board_connect') {
        // A stand-in MicroPython board: prints a reading twice a second and echoes what it is sent.
        const id = (window.__preview.boardId = (window.__preview.boardId || 0) + 1); let n = 0;
        const say = (text) => emit('board-serial', { kind: 'data', id, bytes: [...new TextEncoder().encode(text)] });
        clearInterval(window.__preview.board);
        emit('board-serial', { kind: 'opened', id, path: args.path, baud: args.baud });
        window.__preview.board = setInterval(() => say(`temp=${(21 + 3 * Math.sin(n++ / 4)).toFixed(2)} hum=${40 + (n % 7)}\r\n`), 500);
        window.__preview.boardSay = say;
        setTimeout(() => say(/2101/.test(args.path) ? 'ESP-ROM:esp32c6-20220919\r\nBuild:Sep 19 2022\r\nrst:0x15 (USB_UART_HPSYS),boot:0x6c (SPI_FAST_FLASH_BOOT)\r\n' : '\x1b[32mDemo firmware 1.0\x1b[0m\r\n>>> '), 50);
        return id;
      }
      if (cmd === 'board_live' || cmd === 'board_job') return null;
      if (cmd === 'board_crash') return !/Guru Meditation/.test(args.text) ? null : {
        reason: 'Load access fault', meaning: 'The program used an address it may not, often through a null or freed pointer.', count: 1, note: null,
        places: [
          { address: '0x42000010', function: 'read_sensor', file: 'src/main.cpp', line: 10, in_project: true },
          { address: '0x42000028', function: 'main_task', file: '/idf/components/freertos/app_startup.c', line: 208, in_project: false },
        ],
      };
      if (cmd === 'board_write') { window.__preview.boardSay?.(String.fromCharCode(...args.data).replace(/\r/g, '\r\n')); return null; }
      if (cmd === 'board_disconnect') { clearInterval(window.__preview.board); emit('board-serial', { kind: 'closed', id: args.id, reason: null }); return null; }
      if (cmd === 'board_project' || cmd === 'board_project_set') {
        const usual = { build: 'pio run', upload: 'pio run -t upload --upload-port {port}' };
        if (cmd === 'board_project_set') window.__preview.boardCommands = args.commands;
        const own = window.__preview.boardCommands;
        const sources = Object.keys(window.__preview.boardFiles ?? { 'src/main.cpp': '', 'src/blink.py': '', 'platformio.ini': '' });
        if (!sources.includes('platformio.ini')) {
          const python = sources.some(p => p === 'main.py' || p === 'code.py');
          return { toolchain: python ? 'MicroPython / CircuitPython' : null, commands: own || { build: '', upload: '' }, custom: !!own, needs: null, python, sources };
        }
        return { toolchain: 'PlatformIO', commands: own || usual, custom: !!own, needs: 'Needs PlatformIO Core (pip install platformio).', python: false, sources };
      }
      if (['read_file', 'write_file', 'file_create', 'file_grep', 'search_files'].includes(cmd)) {
        const files = (window.__preview.boardFiles ||= {
          'src/main.cpp': '#include <Arduino.h>\n\nvoid setup() {\n  Serial.begin(115200);\n  pinMode(LED_BUILTIN, OUTPUT);\n}\n\nvoid loop() {\n  digitalWrite(LED_BUILTIN, !digitalRead(LED_BUILTIN));\n  Serial.printf("temp=%.2f\\n", readTemp());\n  delay(500);\n}\n',
          'src/blink.py': 'from machine import Pin\nled = Pin(25, Pin.OUT)\nled.toggle()\nprint("toggled")\n',
          'platformio.ini': '[env:pico]\nplatform = raspberrypi\nboard = pico\nframework = arduino\n',
        });
        if (cmd === 'search_files') {
          return Object.keys(files).filter(path => path.toLowerCase().includes(args.query.toLowerCase())).slice(0, args.limit);
        }
        if (cmd === 'file_grep') {
          const matches = Object.entries(files).flatMap(([path, text]) => text.split('\n').flatMap((line, i) =>
            line.toLowerCase().includes(args.query.toLowerCase()) ? [{ path, line: i + 1, text: line }] : []));
          return { matches: matches.slice(0, args.limit), truncated: matches.length > args.limit, partial: false };
        }
        if (cmd === 'file_create' && Object.hasOwn(files, args.path)) throw new Error('File already exists');
        if (cmd !== 'read_file') files[args.path] = args.content;
        const text = files[args.path] ?? '';
        return { path: args.path, text, size: text.length, truncated: false, sha256: `${text.length}-${[...text].reduce((a, c) => (a * 31 + c.charCodeAt(0)) >>> 0, 7)}` };
      }
      if (cmd === 'board_job_start') {
        const id = (window.__preview.jobId = (window.__preview.jobId || 0) + 1);
        const fails = /readTemp/.test(window.__preview.boardFiles?.['src/main.cpp'] ?? 'readTemp');
        const job = { id, action: args.upload ? 'upload' : 'build', command: args.upload ? `pio run -t upload --upload-port ${args.port}` : 'pio run', running: true, code: null, log: '' };
        const lines = fails
          ? ['Processing pico (platform: raspberrypi; board: pico)\n', 'Compiling .pio/build/pico/src/main.cpp.o\n', "src/main.cpp:10:32: error: 'readTemp' was not declared in this scope\n", '*** [.pio/build/pico/src/main.cpp.o] Error 1\n']
          : ['Processing pico (platform: raspberrypi; board: pico)\n', 'Compiling .pio/build/pico/src/main.cpp.o\n', 'Linking .pio/build/pico/firmware.elf\n', ...(args.upload ? ['Uploading .pio/build/pico/firmware.uf2\n', 'Wrote 73216 bytes\n'] : []), '========= [SUCCESS] Took 3.21 seconds =========\n'];
        setTimeout(() => emit('board-job', { kind: 'started', job }), 0);
        lines.forEach((text, i) => setTimeout(() => emit('board-job', { kind: 'data', id, text }), 150 * (i + 1)));
        setTimeout(() => emit('board-job', { kind: 'exit', id, code: fails ? 1 : 0 }), 150 * (lines.length + 1));
        return job;
      }
      if (cmd === 'board_job_stop' || cmd === 'board_put') return null;
      if (cmd === 'board_run') return /toggle/.test(args.code) ? { stdout: 'toggled\n', stderr: '', finished: true } : { stdout: '', stderr: 'Traceback (most recent call last):\n  File "<stdin>", line 1, in <module>\nNameError: name \'x\' isn\'t defined\n', finished: true };
      if (cmd === 'board_reset' || cmd === 'board_break' || cmd === 'board_lines') return null;
      if (cmd === 'board_capture') {
        if (args.line) {
          const text = `Demo firmware received: ${args.line.text}`;
          return { text, bytes: new TextEncoder().encode(text).length, capped: false };
        }
        const text = window.__preview.calls.filter(c => c === cmd).length % 2
          ? 'Boot complete\nSensor ready\ntemp=21.4\ntemp=22.0\ntemp=21.7\ntemp=22.6'
          : 'Boot complete\nSensor retry\ntemp=21.4\ntemp=24.0\ntemp=25.7\ntemp=26.6';
        return { text, bytes: text.length, capped: false };
      }
      if (cmd === 'provider_setup_open') return 1;
      if (cmd === 'provider_setup_call' && args.method === 'auth_providers') return { providers: [], key_providers: [], endpoint_keys: [] };
      if (cmd === 'provider_setup_close') return;
      if (cmd.endsWith('_list')) return [];
      if (cmd === 'read_transcript_image') {
        const name = args.path.split('/').pop();
        const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256"><defs><linearGradient id="g" x2="1" y2="1"><stop stop-color="#e8744f"/><stop offset="1" stop-color="#5b4bd6"/></linearGradient></defs><rect width="256" height="256" rx="48" fill="url(#g)"/><circle cx="128" cy="128" r="56" fill="none" stroke="#fff" stroke-width="14"/></svg>`;
        return { path: args.path, name, url: `data:image/svg+xml,${encodeURIComponent(svg)}` };
      }
      if (cmd === 'resume') {
        saveCollab();
        snap.sessions.forEach((s) => (s.selected = s.id === args.sessionId));
        snap.sessionId = args.sessionId;
        snap.title = snap.sessions.find(s => s.id === args.sessionId)?.title ?? 'Untitled session';
        publish();
        return 'local';
      }
      if (cmd === 'rename_session') {
        if (args.workspaceRoot !== snap.workspace?.root) throw new Error('The project changed');
        const title = args.title.trim().replace(/\s+/g, ' ');
        if (!title || !snap.sessions.some(s => s.id === args.sessionId)) throw new Error('Invalid session or title');
        patch({
          sessions: snap.sessions.map(s => s.id === args.sessionId ? { ...s, title } : s),
          title: args.sessionId === snap.sessionId ? title : snap.title,
        });
        return;
      }
      if (cmd === 'new_session') {
        if (args.workspaceRoot !== snap.workspace?.root || args.sessionId !== snap.sessionId) {
          throw new Error('The active session changed');
        }
        if (args.onlyIfIdle && snap.turnRunning) throw new Error('Finish the chat’s current work before moving it');
        saveCollab();
        const sessionId = crypto.randomUUID();
        const title = 'Untitled session';
        const sessions = [{ id: sessionId, title, empty: true, selected: true },
          ...snap.sessions.map(s => ({ ...s, selected: false }))];
        patch({ sessionId, title, sessions, entriesFrom: 0, turnRunning: false, historyLoading: false,
          startupDraftKey: null, approvals: [], question: null, plan: [] });
        return args.confirmCreated ? sessionId : null;
      }
      if (cmd === 'capture_paused') return capturePaused;
      if (cmd === 'set_capture_paused') {
        capturePaused = args.paused;
        return;
      }
      if (cmd === 'engine_call') {
        if (args.expectSession) checkDestination(args);
        if (args.method === 'mic_test') {
          // Synthetic levels only: the preview never opens a microphone.
          micTesting = args.params.action === 'start' || (micTesting && args.params.action === 'read');
          return { listening: micTesting, source: micTesting ? 'Preview microphone' : null, level: micTesting ? 0.05 : null,
            threshold: micTesting ? 0.008 : null, speech: micTesting, problem: null };
        }
        if (args.method === 'replay_status') {
          // Synthetic status only: the preview never has access to the screen or microphone.
          const project = projectLayer();
          const isOn = key => (project.get(key) ?? globalSettings.get(key)) === true;
          const enabled = isOn('replay.enabled');
          const recording = enabled && !capturePaused;
          const audio = recording && isOn('replay.audio');
          const microphone = recording && isOn('replay.microphone');
          return { enabled, capture_paused: capturePaused, recording, seconds: 120, span_secs: recording ? 12 : 0, frames: recording ? 6 : 0,
            audio, audio_secs: audio ? 12 : 0, microphone, microphone_secs: microphone ? 10 : 0 };
        }
        if (args.method === 'set_session_review_threshold') {
          checkDestination(args);
          if (snap.turnRunning) throw { code: 'busy', message: 'Agent busy' };
          const { session_id, signal, value } = args.params;
          if (session_id !== snap.sessionId) throw { code: 'scope_changed', message: 'The active session changed' };
          const report = snap.sessionReview ?? { critical: false, metrics: [] };
          const thresholds = report.thresholds ?? { reasoning: 30, reads: 5, repeats: 3, wandering: 0 };
          const sessionReview = { ...report, thresholds: { ...thresholds, [signal]: value } };
          patch({ sessionReview });
          return sessionReview;
        }
        if (args.method === 'set_setting' || args.method === 'reset_setting') {
          const { key, scope, value } = args.params;
          const layer = scope === 'project' ? projectLayer() : globalSettings;
          if (args.method === 'set_setting') { layer.set(key, value); return { saved: true }; }
          const removed = layer.delete(key);
          if (removed) layer.set(`reset:${key}`, true);
          return { removed };
        }
        if (args.method === 'apply_settings') {
          if (snap.turnRunning) throw { code: 'busy', message: 'Agent busy' };
          return { applied: 'rebuild' };
        }
        if (args.method === 'set_role_model') {
          const { role, provider, model_id: model, route_id, thinking } = args.params;
          const route = route_id && inventory.find(row => row.provider === provider && row.model_id === model && row.route_id === route_id);
          if (route_id && !route) throw new Error('Exact chat route was not found');
          globalSettings.set(`model_roles.${role}`, { provider, model,
            ...(route?.base_url && { base_url: route.base_url }), ...(route?.account_id && { account_id: route.account_id }),
            ...(thinking && { thinking }) });
          return {};
        }
        if (args.method === 'get_settings' && args.params?.key?.startsWith('browser.')) {
          const { key } = args.params;
          return { key, value: globalSettings.get(key) ?? (key === 'browser.relay_url' ? '' : false), scope: 'global' };
        }
        if (args.method === 'get_settings') {
          const roles = new Map([
            ['model_roles.embedding', { provider: 'ollama', model: 'embeddinggemma:latest' }],
            ...[...globalSettings].filter(([key]) => key.startsWith('model_roles.')),
          ]);
          const key = args.params?.key;
          if (key && roles.has(key)) return { key, value: roles.get(key), scope: 'global' };
          return { settings: [...roles].flatMap(([key, value]) => Object.entries(value)
            .map(([field, value]) => ({ key: `${key}.${field}`, value, redacted: false }))) };
        }
        if (args.method === 'image_settings') {
          const role = globalSettings.get('model_roles.image');
          return role ? { ok: true, role, model: role.model, api: 'images', options: {} }
            : { ok: false, error: 'No image model assigned.', role: null, options: {} };
        }
        // Rows captured from the engine's get_model_settings; only the rules the popup shows are imitated.
        if (args.method === 'get_model_settings' || args.method === 'set_model_setting') {
          const { provider, model_id, path, value } = args.params;
          const key = `preview.model_settings.${provider}/${model_id}`;
          const saved = globalSettings.get(key) ?? {};
          const rows = (modelSettings[provider] ?? modelSettings.anthropic).map(row => ({ ...row, value: saved[row.path] ?? row.value }));
          if (args.method === 'get_model_settings') {
            const at = name => rows.find(row => row.path === name)?.value;
            return { profile: 'preview', settings: rows.map(row => {
              const met = row.needs === 'thinking' ? at('thinking') === 'false' : ![null, undefined, 'false', 'none'].includes(at(row.needs));
              return row.needs && met ? { ...row, unsupported: null, needs: null } : row;
            }) };
          }
          const row = rows.find(row => row.path === path);
          if (row?.range && value !== null && !(Number(value) >= row.range.min && Number(value) <= row.range.max))
            throw new Error(`Enter ${row.range.min} to ${row.range.max}`);
          globalSettings.set(key, { ...saved, [path]: value });
          return { saved: true };
        }
        if (args.method === 'list_models' && args.params?.inventory && !params.has('legacy-inventory')) {
          const role = args.params.purpose;
          const exact = args.params.exact_routes;
          return { inventory_version: 1, models: inventory.filter(row => (!role || row.role_readiness[role]) && (exact || !row.route_id)).map(row => ({
            ...row, sources: [...row.sources, ...[...globalSettings].flatMap(([key, saved]) => key.startsWith('model_roles.') &&
              saved.provider === row.provider && saved.model === row.model_id && saved.base_url === row.base_url && saved.account_id === (row.account_id || undefined)
                ? [`role:${key.slice('model_roles.'.length)}`] : [])],
          })) };
        }
        if (args.method === 'list_models' && args.params?.provider && !args.params.inventory) {
          const id = args.params.provider;
          const key = `providers.${id}`;
          if (projectLayer().has(key) || globalSettings.has(key)) {
            return { models: [], checked: { provider_status: [{ id, state: 'reachable', models: 1 }] } };
          }
        }
        if (args.method === 'list_models') return { models: args.params?.purpose ? [] : [
          { provider: 'anthropic', model_id: 'claude-sonnet-4-5', label: 'Claude Sonnet 4.5', thinking_levels: ['high'], sources: ['main'] },
        ] };
        if (args.method === 'runtime_update') {
          const id = 'llama-cpp';
          const receipt = 'preview-runtime-update-receipt';
          if (args.params?.action === 'check') return { rows: [
            { id, status: 'Available', detail: '1.0 → 1.1 (Homebrew)' },
            { id: 'browser-runtime', status: 'Manual', detail: 'Installed with Dial.' },
          ] };
          if (args.params?.action === 'review' && args.params.id === id) return {
            detail: `llama-cpp: Available — 1.0 → 1.1 (Homebrew)\nDestination: /opt/homebrew/bin/llama-server\nargv: "/opt/homebrew/bin/brew" ["upgrade", "llama.cpp"]\nenv: []\nOnly if approved: /setup update ${id} yes`,
            receipt,
          };
          if (args.params?.action === 'apply' && args.params.id === id && args.params.receipt === receipt)
            return { detail: 'Simulated update complete' };
          throw new Error('Review the demo update first.');
        }
        if (args.method === 'session_tree' && args.params?.compare_entry_id) {
          const id = args.params.compare_entry_id;
          const active = { entry_id: 'b', answer: { entry_id: 'b', text: 'The clock is read twice per request.' }, turn: 1, outcome: 'answered', files: [], checks: null };
          const alternative = { entry_id: 'c', answer: { entry_id: 'd', text: 'Injected a fake clock into the limiter tests.' }, turn: 2, outcome: 'completed',
            files: [{ path: 'src/limiter.test.ts', workspace: 'differs' }], checks: [{ name: 'Limiter tests', status: 'passed', reused: true }, { name: 'Lint', status: 'passed', reused: false }], checks_current: false };
          return { session_id: snap.sessionId, comparison: { ...(id === 'c' ? alternative : active), entry_id: id, active, common_ancestor_id: 'a' } };
        }
        const fixtures = {
          project_understanding: {
            coverage_partial: true, indexed_files: 8, source_files: 1240, symbol_index: { files: 1105, declarations: 18342, complete: true }, saved_findings: 1,
            architecture: { summary: 'API server', components: [], gaps: [], relationships: [{ path: 'src/server/router.rs', line: 3, declaration: 'use crate::server::limiter;', status: 'stale' }] },
            synthesis: { status: 'model observations; source and dependency freshness checked, semantics unverified', partial: true, indexed_files: 8, supplied_files: 3,
              sections: [
                { id: 'limiter', kind: 'component', title: 'Request rate limiter', summary: 'The router checks a per-client token bucket before running authenticated handlers.', status: 'fresh', source_status: 'unchanged', sources: [{ path: 'src/server/limiter.rs', digest: 'demo-limiter' }] },
                { id: 'router', kind: 'entry_point', title: 'HTTP routing', summary: 'The shared router wires the limiter into the API routes.', status: 'stale', source_status: 'changed', sources: [{ path: 'src/server/router.rs', digest: 'demo-router' }, { path: 'src/server/limiter.rs', digest: 'demo-limiter' }] },
              ], unknowns: ['Do background requests share the same quota?'],
            },
            findings: [{ topic: 'Rate limiter tests', summary: 'Tests can inject a clock to avoid timing-dependent failures.', status: 'unchecked', source_status: 'fresh', behavior_status: 'unverified', sources: [{ path: 'tests/limiter.rs', digest: 'demo-tests' }] }],
            files: ['src/server/limiter.rs', 'src/server/router.rs', 'src/server/auth.rs', 'src/main.rs', 'src/lib.rs', 'tests/limiter.rs', 'tests/router.rs', 'Cargo.toml'].map((path, i) => ({ path, outline: i === 0 ? 'struct TokenBucket\nfn take' : '', status: i === 1 ? 'stale' : 'fresh' })),
          },
          memory: args.params?.command === 'view' ? { view: { banks: [
            { scope: 'project', total: 1, facts: [{ ref: '1', revision: 1, content: 'Use the fake clock in rate-limiter tests.' }] },
            { scope: 'global', total: 0, facts: [] },
          ] } } : args.params?.command?.startsWith('search ') ? { entries: [{ content: 'Use the fake clock in rate-limiter tests.' }].filter(f => f.content.toLowerCase().includes(args.params.command.slice(7).toLowerCase())) } : { backend: 'provenance', active: true },
          training_status: { format: args.params?.model === 'demo/gguf' ? 'gguf' : 'mlx', gguf_file: args.params?.model === 'demo/gguf' ? '/models/example.gguf' : null, unavailable: args.params?.model === 'demo/gguf' ? 'GGUF weights cannot be trained in place. Prepare a separate checkpoint or choose the matching MLX source weights.' : null, enabled: true, compute_paused: false, paused: false, minimum: 24, validation_minimum: 1, verified_turns: 4, approved_snapshots: 12, job: null, version: null },
          stats: { report: { by_tool: [
            { tool: 'bash', calls: 20, avg_ms: 300, error_breakdown: { command_or_check: 3, execution_failure: 1, unclassified: 0 } },
            { tool: 'edit', calls: 12, avg_ms: 50, error_breakdown: { command_or_check: 0, execution_failure: 2, unclassified: 1 } },
          ] } },
          list_hooks: {
            events: ['session_start', 'session_end', 'user_prompt_submit', 'pre_tool_use', 'post_tool_use', 'stop'],
            hooks: [
              { event: 'pre_tool_use', matcher: 'bash', command: ['./scripts/guard.sh', '--strict'], timeout_secs: 30, fails_closed: true },
              { event: 'stop', command: ['osascript', '-e', 'display notification "Dial finished"'], timeout_secs: 0, fails_closed: false },
            ],
          },
          diagnostic_report: { text: 'Dial: 0.0.0-preview\nPlatform: preview\nProvider: preview\nModel: preview' },
          ssh_hosts: { hosts: [
            { name: 'build-box', host: '10.0.0.9', user: 'ops', port: 2222, key: null, origin: 'dial', source: null },
            { name: 'pi', host: 'raspberrypi.local', user: 'pi', port: null, key: '~/.ssh/id_ed25519', origin: 'ssh_config', source: '/Users/demo/.ssh/config' },
          ] },
          create_worktree: { path: '/Users/demo/code/site-wt-1', branch: 'wt-1', carried_changes: false },
          remove_worktree: { path: '/Users/demo/code/site-wt/rate-limit', branch: 'fix/rate-limit', removed: true },
          list_worktrees: { repository: true, worktrees: [
            { path: '/Users/demo/code/site', branch: 'main', head: '7af2f53ab798', primary: true, current: true, bare: false, detached: false, locked: false },
            { path: '/Users/demo/code/site-wt/rate-limit', branch: 'fix/rate-limit', head: 'ffe0adcffce8', primary: false, current: false, bare: false, detached: false, locked: false },
          ] },
          import_candidates: { source: 'claude', candidates: [
            { id: '3f2a9c1e', title: 'Fix flaky limiter test', path: '/Users/demo/.claude/projects/site/3f2a9c1e.jsonl', modified: 1764000000 },
          ] },
          computer_status: { enabled: true, max_width: 1440, max_height: 900, capabilities: { backend: 'macos', capturePermission: 'denied', inputPermission: 'granted' }, unavailable: null },
          session_tree: { session_id: snap.sessionId, nodes: [
            { id: 'a', parent: null, depth: 0, kind: 'user', text: 'Why does the limiter test flake?', label: null, ts: '2026-11-25T08:00:00Z', on_active_branch: true, current: false, children: 2 },
            { id: 'b', parent: 'a', depth: 1, kind: 'assistant', text: 'The clock is read twice per request…', label: 'diagnosis', ts: '2026-11-25T08:01:00Z', on_active_branch: true, current: true, children: 0 },
            { id: 'c', parent: 'a', depth: 1, kind: 'user', text: 'Try a fake clock instead', label: null, ts: '2026-11-25T08:03:00Z', on_active_branch: false, current: false, children: 0 },
          ] },
        };
        const settings = {
          model_profiles: { fast: { provider: 'openai', model: 'gpt-5-mini', reasoning_effort: 'low' }, deep: { provider: 'anthropic', model: 'claude-opus-4', reasoning_effort: 'high', context_window: 200000 } },
          model_profile: 'deep',
          integrations: ['computer'],
        };
        // Routines: a small in-memory schedule store so the dialog can list, add and remove.
        if (args.method === 'list_schedules') return { schedules: previewSchedules.map(entry => ({ entry,
          last_run: entry.id === 'briefing' ? Math.floor(Date.now() / 1000) - 3600 * 5 : null,
          session_ids: entry.id === 'briefing' ? ['briefing-run'] : [], last_session_id: entry.id === 'briefing' ? 'briefing-run' : null,
          next_run: entry.at?.length ? Math.floor(Date.now() / 1000) + 3600 * 14 : null,
          access: entry.approval === 'auto' ? 'all tools approved' : 'read-only' })) };
        if (args.method === 'schedule_status') return { running: routinesRunning };
        if (args.method === 'add_schedule') {
          const { prompt, at, days, approve_all } = args.params;
          if (!at?.length && !args.params.every) throw new Error('a schedule needs --every, --at or --watch');
          const id = args.params.id ?? `s${previewSchedules.length + 1}`;
          const entry = { id, prompt, at, days: days ?? [], approval: approve_all ? 'auto' : 'readonly', allow: [], paused: !!args.params.paused };
          const index = previewSchedules.findIndex(saved => saved.id === id);
          if (args.params.replace && index >= 0) previewSchedules[index] = entry;
          else previewSchedules.push(entry);
          return { id, saved: true, access: approve_all ? 'all tools approved' : 'read-only', requires_runner: true };
        }
        if (args.method === 'remove_schedule') {
          previewSchedules.splice(previewSchedules.findIndex(entry => entry.id === args.params.id), 1);
          return { removed: true };
        }
        // Project checks: tests replace this list and read the recorded calls.
        if (['list_checks', 'add_check', 'edit_check', 'remove_check', 'run_shell'].includes(args.method)) {
          const checks = window.__projectChecks ??= { calls: [], configured: [{ name: 'tests', command: 'npm test', file_extensions: ['ts'], timeout_secs: 0 }],
            suggested: [{ name: 'lint', command: 'npm run lint', file_extensions: [], timeout_secs: 0 }] };
          if (args.method === 'list_checks') return { enabled: true, changed_files: 0, automatic: [], configured: checks.configured, suggested: checks.suggested };
          checks.calls.push({ method: args.method, params: args.params });
          if (args.method === 'run_shell') return { approved: true, text: 'All tests passed', is_error: false, interrupted: false };
          const { confirm: _confirm, ...check } = args.params;
          if (args.method === 'add_check') checks.configured = [...checks.configured, check];
          if (args.method === 'edit_check') checks.configured = checks.configured.map(saved => saved.name === check.name ? { ...saved, ...check } : saved);
          if (args.method === 'remove_check') checks.configured = checks.configured.filter(saved => saved.name !== check.name);
          checks.suggested = checks.suggested.filter(row => !checks.configured.some(saved => saved.name === row.name));
          return { name: check.name, scope: 'project', saved: true, apply_settings: true };
        }
        // Tests set `__undoPreview` to show files or a refusal; without it no file changes.
        if (args.method === 'undo_preview') return { turns: args.params.turns, files: null, messages: 2, prompt: null, blocked: null, ...window.__undoPreview };
        if (args.method in fixtures) return fixtures[args.method];
        if (args.method === 'get_settings' && args.params?.key in settings) return { key: args.params.key, value: settings[args.params.key], scope: 'global' };
      }
      if (cmd === 'engine_choice_get') return { choice: null, overriddenBy: null };
      if (cmd === 'browser_extension_status') return window.__chromeExtension ?? { connected: false, message: `no relay is listening on 127.0.0.1:${args.port}.` };
      if (cmd === 'browser_extension_install') return '/Users/demo/.dial/browser-extension';
      if (cmd === 'relay') return { bind: args.action === 'start' ? args.bind : null };
      if (cmd === 'file_git_log') return [
        { sha: '7af2f53ab7981c2d', subject: 'Keep the limiter clock monotonic', author: 'Ada', date: '2026-11-25T08:00:00Z', refs: 'HEAD -> main' },
        { sha: 'ffe0adcffce81a90', subject: 'Add rate limiter', author: 'Bo', date: '2026-11-24T08:00:00Z', refs: '' },
      ];
      // A repository whose uncommitted changes are the session's edits, in a Rust project.
      if (cmd === 'file_git_status') return { repo: true, branch: 'feature/rate-limit', nestedRepos: [], files: [
        { path: 'src/server/limiter.rs', status: 'U', added: 95, removed: 0, unstaged: true },
        { path: 'src/server/router.rs', status: 'M', added: 4, removed: 1, unstaged: true },
      ] };
      if (cmd === 'file_git_stash') return [];
      if (cmd === 'reconnect' && snap.workspace) {
        if (args?.expectSession) checkDestination(args);
        settingsRevision = 0;
        patch({ engineId: snap.engineId + 1, settingsPage: null });
        return;
      }
      if (cmd === 'voice_setup') {
        checkDestination(args);
        const project = projectLayer();
        if (args.kind === 'speaker' && (project.get('voice.tts.backend') ?? globalSettings.get('voice.tts.backend')) === 'piper') {
          if (previewPiperVoices.some(voice => voice.id === args.choice)) {
            installedPiper.add(args.choice);
            project.set('voice.tts.piper_model', args.choice);
          }
          const selected = project.get('voice.tts.piper_model');
          const options = previewPiperVoices.map(voice => ({ ...voice, installed: installedPiper.has(voice.id), selected: voice.id === selected }));
          return selected ? { ready: true, options } : { ready: false, problem: 'Piper needs a program and voice.', options };
        }
        return { ready: true, options: [] };
      }
      if (cmd === 'voice_mute') {
        checkDestination(args);
        patch({ voice: { ...snap.voice, muted: args.muted, spokenReplies: !args.muted } });
        return;
      }
      if (cmd === 'set_model' || cmd === 'set_thinking' || cmd === 'change_session' || (cmd === 'apply_model_preset' && snap.turnRunning)) {
        checkDestination(args);
        if (!args.cancel) return changeAfterTurn(cmd, args);
        const withdrawn = waiting.find(w => w.args.method === args.method && JSON.stringify(w.args.params) === JSON.stringify(args.params));
        waiting = waiting.filter(w => w !== withdrawn);
        withdrawn?.resolve(false);
        showWaiting();
        return !!withdrawn;
      }
      if (cmd === 'write_setting') {
        checkDestination(args);
        const { write, scope } = args;
        const layer = scope === 'global' ? globalSettings : projectLayer();
        const reply = write.action === 'reset' ? { removed: layer.delete(write.key) } : { saved: true };
        if (reply.removed) layer.set(`reset:${write.key}`, true);
        if (write.action === 'set') for (const [key, value] of Object.entries({ ...write.linked, [write.key]: write.value })) {
          layer.set(key, value);
        }
        refreshSettings();
        return reply;
      }
      if (['send_prompt', 'steer', 'undo_turn', 'export_session', 'retry_turn', 'compact_session'].includes(cmd)) {
        checkDestination(args);
        if (snap.connection.state !== 'live') throw new Error('Dial is not connected');
        if (cmd === 'export_session') {
          // The browser preview never writes files. Record the confirmed destination.
          window.__preview.lastExport = { path: args.path, sessionId: snap.sessionId, engineId: snap.engineId };
          patch({ toast: `Preview export: ${args.path}` });
          return null;
        }
        if (cmd === 'steer') {
          if (!snap.turnRunning) throw new Error('The turn is not running');
          const text = args.text.trim();
          if (!text) throw new Error('Type the guidance to add');
          patch({ entriesFrom: snap.entries.length, entriesTail: [{ kind: 'notice', message: text, lane: 'user', noticeKind: 'steer' }] });
          return null;
        }
        if (snap.turnRunning) throw new Error('A turn is already running');
        if (cmd === 'retry_turn') {
          if (!snap.entries.some(entry => entry.kind === 'user')) throw new Error('There is no prompt to retry');
          patch({ turnRunning: true });
          return null;
        }
        if (cmd === 'compact_session') {
          if (!snap.entries.length) throw new Error('There is nothing to compact yet');
          const handoff = args.method === 'handoff';
          return { compacted: !handoff, context_reset: handoff };
        }
        if (cmd === 'undo_turn') {
          const at = snap.entries.findLastIndex(entry => entry.kind === 'user');
          if (at < 0) throw new Error('There is no turn to undo');
          const dropped = snap.entries.length - at;
          patch({ entriesFrom: at, entriesTail: [] });
          return { outcome: 'complete', dropped };
        }
        const text = args.text.trim();
        const images = (args.images?.length ?? 0) + (args.inlineImages?.length ?? 0);
        if (!text && !images && !args.documents?.length) throw new Error('The prompt is empty');
        patch({ turnRunning: true, entriesFrom: snap.entries.length, entriesTail: [{ kind: 'user', text, images }] });
        return { displayed: images ? text : null, identityId: null };
      }
      if (['abort', 'approve', 'set_approval', 'question_presented', 'answer_question'].includes(cmd)) {
        checkDestination(args);
        if (cmd === 'abort') patch({ turnRunning: false });
        if (cmd === 'approve') patch({ approvals: snap.approvals.filter(a => a.approvalId !== args.approvalId) });
        if (cmd === 'set_approval') patch({ approval: args.mode });
        if (cmd === 'answer_question') patch({ question: null });
        return;
      }
      if (cmd === 'refresh_settings') {
        // Browser scenarios can replace this response or pause it without changing the shipped bridge.
        checkDestination(args);
        return refreshSettings();
      }
      if (cmd === 'apply_saved_settings') {
        if (args?.expectSession) checkDestination(args);
        if (!snap.workspace || snap.connection.state !== 'live') throw new Error('Dial is not connected');
        refreshSettings();
        return true;
      }
      // Rosters and jobs for the Activity, Workers and Peers panels.
      if (cmd === 'watch_workers') return [
        { id: 'w1', watchToken: 'preview-w1', name: 'Test writer', status: 'running', phase: 'editing', role: 'tests', model: 'claude-sonnet-4-5', steps: 12, started_ms: 1, task: 'Add Retry-After coverage to the limiter tests.' },
        { id: 'w2', watchToken: 'preview-w2', name: 'Docs pass', status: 'done', phase: 'done', role: 'docs', steps: 6, started_ms: 2, task: 'Document the rate_limit settings.', result: 'Added a section to README.md.' },
      ];
      if (cmd === 'watch_peers') return { session_id: args.sessionId, scopes: ['src/server'], overlapping: [], queued: 0, rows: [
        { id: 'peer-7f3a', summary: 'Migrate settings to TOML', phase: 'working', scopes: ['src/config'], model: 'gpt-5', overlapping: [], messages: [] },
      ] };
      if (cmd === 'engine_call' && args.method === 'list_jobs') return {
        jobs: [{ name: 'dev-server', command: 'npm run dev', status: 'running', running: true, stop_requested: false, terminal: false }],
        persistent_jobs: [],
      };
      if (cmd === 'submit_feedback') {
        console.info('[preview] submit_feedback', args.submission);
        return null;
      }
      if (cmd === 'list_dir') return args.path ? [] : [
        { name: 'src', path: 'src', dir: true },
        { name: 'Cargo.toml', path: 'Cargo.toml', dir: false },
        { name: 'README.md', path: 'README.md', dir: false },
      ];
      return null;
    },
  };
  window.__dialDevEventInternals = { unregisterListener() {} };

  /**
   * Elements that run past the right edge of their pane (sidebar, conversation, inspector,
   * settings) or the window without a scrolling or clipping box in between: the overflow a
   * reader sees as cut-off text or controls. Returns short descriptions; with `outline`, marks them.
   */
  window.__uiCheck = (outline = false) => {
    const found = [];
    const panes = '.sidebar, .main, .inspector, .settings, .welcome, [role="dialog"]';
    for (const el of document.querySelectorAll('#app *, body > [role], .overlay *')) {
      const box = el.getBoundingClientRect();
      if (!box.width || !box.height || getComputedStyle(el).visibility === 'hidden') continue;
      const pane = el.closest(panes);
      const limit = pane && pane !== el ? pane.getBoundingClientRect().right : window.innerWidth;
      if (box.right <= limit + 1) continue;
      let clipped = false;
      for (let up = el.parentElement; up && up !== pane; up = up.parentElement) {
        if (getComputedStyle(up).overflowX !== 'visible') { clipped = true; break; }
      }
      if (clipped) continue;
      if (el.parentElement && el.parentElement.getBoundingClientRect().right > limit + 1 && found.some((f) => f.el === el.parentElement)) continue;
      found.push({ el, what: `${el.tagName.toLowerCase()}.${[...el.classList].join('.')} "${(el.textContent || '').trim().slice(0, 40)}" +${Math.round(box.right - limit)}px` });
      if (outline) el.style.outline = '2px solid red';
    }
    return found.map((f) => f.what);
  };
  // Startup awaits the fixture and app imports, so the page load event may already have fired.
  const expand = state === 'demo' && params.get('expand') !== '0';
  const showFeedback = params.has('feedback') && params.get('feedback') !== '0';
  if (expand || params.has('check') || showFeedback) return () => setTimeout(async () => {
    if (expand) await expandTranscript();
    if (showFeedback) {
      const { openFeedbackPrompt } = await import('../src/feedbackPrompt.ts');
      openFeedbackPrompt(params.get('feedback') === 'manual');
    }
    if (!params.has('check')) return;
    const problems = window.__uiCheck(true);
    console[problems.length ? 'warn' : 'info'](`UI check: ${problems.length} overflowing element(s)`, problems);
  }, showFeedback && !expand ? 150 : 800);
}

// Open every disclosure in the conversation by using its own control, so what shows is what a
// reader would get. Opening one can mount more, hence the passes; each control is used once.
async function expandTranscript() {
  const used = new WeakSet();
  const scope = ['.scroller .row', '.scroller .turn-summary', '.scroller .transcript-footer'];
  const closed = scope.flatMap((root) => [`${root} [aria-expanded="false"]:not([aria-haspopup]):not(:disabled)`, `${root} details:not([open]) > summary`]).join(',');
  for (let pass = 0; pass < 8; pass++) {
    const controls = [...document.querySelectorAll(closed)].filter((el) => !used.has(el));
    if (!controls.length) break;
    for (const el of controls) {
      used.add(el);
      el.click();
    }
    await new Promise((done) => setTimeout(done, 100));
  }
  document.documentElement.dataset.demoExpanded = 'true';
}

// Realistic Companion board contents in every state the tabs render, so layout work sees real
// lengths, not empty lists. Times are relative to now.
function companionMind() {
  const now = Math.floor(Date.now() / 1000);
  const ago = minutes => now - minutes * 60;
  const delegation = (id, goal, state, summary, started, updated) => ({
    id, goal, state, summary, prompt: goal, sessionId: `delegate-${id}`, startedAt: ago(started), updatedAt: ago(updated),
  });
  return {
    notes: [
      { id: 1, kind: 'preference', text: 'Prefers small, reviewable commits with the check command in the message.', createdAt: ago(9000), updatedAt: ago(9000) },
      { id: 2, kind: 'decision', text: 'Rate limiter keys on the authenticated client id, not the source IP, because the corporate proxy collapses every office onto two addresses.', createdAt: ago(4300), updatedAt: ago(1200) },
      { id: 3, kind: 'decision', text: 'Keep the token bucket in-process; Redis is only for the shared quota counters.', createdAt: ago(2900), updatedAt: ago(2900) },
      { id: 4, kind: 'person', text: 'Priya owns the gateway config and reviews anything under deploy/.', createdAt: ago(7000), updatedAt: ago(7000) },
      { id: 5, kind: 'project', text: 'Integration tests need `REDIS_URL`; CI provides it, locally use `make redis`.', createdAt: ago(600), updatedAt: ago(45) },
    ],
    episodes: [
      [ago(1500), 'Reproduced the burst rejection with 40 parallel requests from one client id.'],
      [ago(320), 'Agreed to raise the burst size to 20 and keep the refill rate unchanged.'],
      [ago(30), 'Reviewed the limiter patch; asked for a regression test covering proxy headers.'],
    ],
    leads: [
      { id: 6, title: 'X-Forwarded-For is trusted from any hop', why: 'Clients could spoof their id if the gateway forwards the header unchanged.', source: 'src/server/limiter.rs:88', createdAt: ago(200) },
      { id: 7, title: 'Retry-After header is missing on 429 responses', why: 'SDK clients back off with a fixed delay and retry in lockstep.', source: null, createdAt: ago(90) },
    ],
    proposals: [
      { id: 8, kind: 'edit', title: 'Document the burst settings in the operator guide', detail: 'Add a "Rate limits" section to docs/operations.md with the new burst size, refill rate and how to override them per tenant.', createdAt: ago(25) },
    ],
    tasks: [
      { id: 9, goal: 'How do other gateways (Envoy, Kong, nginx) size token-bucket bursts for authenticated clients behind shared proxies?', state: 'running' },
      { id: 10, goal: 'Audit every place that reads X-Forwarded-For', state: 'queued' },
    ],
    findings: [
      { id: 11, goal: 'Why do bursts from the proxy hit the limit?', failed: false, finishedAt: ago(140),
        result: 'All requests from the office proxy share one key because `client_key()` falls back to the peer address when the auth header is parsed after the limiter.\n\nMoving the limiter after authentication (src/server/router.rs:41) fixes the collapse; the existing tests never set an auth header, so they did not catch it.' },
      { id: 12, goal: 'Benchmark the in-process bucket against the Redis-backed limiter', failed: true, finishedAt: ago(60 * 26),
        result: 'Could not finish: `cargo bench` needs the nightly toolchain, which is not installed in this project.' },
    ],
    delegations: [
      delegation(13, 'Add a regression test for proxy-forwarded bursts', 'needs_approval', 'Wants to run `cargo test -p server limiter` with network access.', 18, 2),
      delegation(14, 'Draft the Retry-After header change', 'needs_answer', 'Asks whether Retry-After should be seconds or an HTTP date.', 40, 6),
      delegation(15, 'Move the limiter after authentication in the router', 'running', 'Editing src/server/router.rs and updating the middleware order tests.', 12, 1),
      delegation(16, 'Update the operator guide with the new burst settings', 'queued', null, 3, 3),
      delegation(17, 'Bump the burst size to 20 and refresh the snapshots', 'done', 'Changed config/limits.toml and regenerated 3 snapshot files; all limiter tests pass.', 180, 150),
      delegation(18, 'Profile Redis round trips under load', 'failed', 'Stopped: the load generator could not reach localhost:6379.', 300, 290),
    ],
    delegationNotice: null,
    held: false, stepsLeft: 6, checkInAt: null,
  };
}
