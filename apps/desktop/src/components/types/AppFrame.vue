<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { openExternal, snapshot } from "../../bridge";
import { appearance, resolvedTheme } from "../../appearance";
import { ask } from "../../confirmation";
import { loadAsset, sendInType, typeApi, type Fields, type Full } from "../../savedTypes";
import { ui } from "../../ui";
import * as typeHost from "../../typeHost";
import { typeAction } from '../../typeActions';
import { proposeTypeRoutine } from '../../routines';
import { openInBrowser } from '../../workspace';

/**
 * A type's own app: the agent's HTML, served by the `dialtype:` scheme with the `window.dial`
 * runtime (`src-tauri/src/types/runtime.js`). The frame is sandboxed without same-origin access,
 * so it cannot reach this window, its files or its IPC. It talks to this host by message only,
 * and every request it makes is checked here and again by the Rust side.
 */
const props = defineProps<{ full: Full; platform: string; previewKey?: string }>();
const hostId = props.previewKey ?? props.full.def.id;

const frame = ref<HTMLIFrameElement | null>(null);
const id = computed(() => props.full.def.id);
const src = computed(() => {
  const base = props.platform === "windows" ? "http://dialtype.localhost" : "dialtype://localhost";
  return `${base}/${id.value}/${props.previewKey ? "preview" : "live"}/${props.full.appVersion}`;
});

/** Asset names look like this; nothing else from the frame is ever read as a file. */
const ASSET = /^[0-9a-f]{32}\.(png|jpg|gif|webp)$/;
/** Images saved by the app since the last reload of the type, until the next one lists them. */
const saved: Record<string, string> = {};
let ready = false;

function assetNames(): Set<string> {
  const names = new Set<string>();
  const visit = (value: unknown) => {
    if (typeof value === "string") {
      if (ASSET.test(value)) names.add(value);
    } else if (Array.isArray(value)) value.forEach(visit);
  };
  for (const item of props.full.items) Object.values(item.fields).forEach(visit);
  return names;
}

async function images(): Promise<Record<string, string>> {
  const out: Record<string, string> = { ...saved };
  const root = props.full.assets.replace(/[\\/]+$/, "");
  await Promise.all(
    [...assetNames()].slice(0, 200).map(async (name) => {
      try {
        out[name] = (await loadAsset(`${root}/${name}`)).url;
      } catch {
        // A missing image is left out; the app shows what it can.
      }
    }),
  );
  return out;
}

function post(message: object) {
  frame.value?.contentWindow?.postMessage({ dial: 1, ...message }, "*");
}

/** The app's colours as they are now, which the runtime sets as `--dial-*` on the page. */
const THEME = ["bg", "surface", "raised", "hover", "border", "border-strong", "text", "text-muted", "accent", "on-accent", "success", "warning", "danger", "font-ui", "font-mono"];
function theme() {
  const style = getComputedStyle(frame.value ?? document.documentElement);
  return { scheme: resolvedTheme(), values: Object.fromEntries(THEME.map((name) => [name, style.getPropertyValue(`--${name}`).trim()])) };
}
watch([resolvedTheme, () => appearance.palette], () => { if (ready) post({ kind: "theme", theme: theme() }); }, { flush: "post" });

let dataRevision = 0;
async function sendData() {
  if (!ready) return;
  const revision = ++dataRevision;
  typeHost.update(hostId, { loaded: false, version: props.full.appVersion, checks: undefined });
  const { def, items, state } = props.full;
  const type = { id: def.id, name: def.name, description: def.description, icon: def.icon, accent: def.accent, fields: def.fields };
  const preview = !!props.previewKey;
  const data = JSON.parse(JSON.stringify({ kind: "data", type, items, state, revision, preview, builtIn: preview && !!def.layout }));
  data.theme = theme();
  data.images = await images();
  if (ready && revision === dataRevision) post(data);
}

watch(() => props.full, () => void sendData());

/** Only plain values for item fields; image values must be asset names the app already holds. */
function fieldsFrom(value: unknown): Fields | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  return JSON.parse(JSON.stringify(value)) as Fields;
}

let pending: AbortController | undefined;

async function requestAction(op: string, args: Record<string, unknown>, port?: MessagePort) {
  if (props.previewKey) throw Error('Type previews are read-only');
  const action = typeAction(op, args);
  const current = snapshot.value;
  if (!ready || pending || !current?.workspace || !current.canSend || current.turnRunning ||
      ui.typeOpen !== hostId || ui.typeMode !== 'type' || document.activeElement !== frame.value) {
    throw new Error('Use a button in the open Type while Dial is idle');
  }
  const root = current.workspace.root;
  const { engineId, sessionId } = current;
  const session = props.full.def.sessions[root];
  const controller = new AbortController();
  pending = controller;
  const { signal } = controller;
  if (port) port.onmessage = e => { if (e.data?.cancel === true) controller.abort(); };
  const active = () => {
    const now = snapshot.value;
    return !signal.aborted && now?.canSend && !now.turnRunning && now.workspace?.root === root &&
      now.engineId === engineId && now.sessionId === sessionId && ui.typeOpen === hostId && ui.typeMode === 'type';
  };
  try {
    const approved = await ask(action.op === 'publish' ? action.review : action.text, {
      title: action.title, okLabel: action.okLabel, kind: op === 'generate' ? 'info' : 'warning',
    }, signal);
    if (!approved) return false;
    if (!active()) throw Error('The active chat changed. Try again.');
    if (action.op === 'schedule') return proposeTypeRoutine(hostId, action.text, root);
    if (action.op === 'connect') {
      openInBrowser(action.url);
      return true;
    }
    if (action.op === 'generate') {
      if (!port) throw Error('Missing generation channel');
      const stop = watch(active, valid => { if (!valid) controller.abort(); }, { flush: 'sync' });
      try {
        return await typeApi.generate(action.text, signal, delta => port.postMessage({ delta }));
      } finally { stop(); }
    }
    if (!await sendInType(hostId, action.text, [], { session, signal })) {
      throw new Error('Request not sent. Check the Type chat before retrying.');
    }
    return true;
  } finally { pending = undefined; }
}

async function answer(op: string, args: Record<string, unknown>): Promise<unknown> {
  if (props.previewKey) throw new Error("Type previews are read-only");
  const typeId = id.value;
  switch (op) {
    case 'connect':
    case 'publish':
    case 'schedule':
    case 'ask': return requestAction(op, args);
    case "add": {
      const fields = fieldsFrom(args.fields);
      if (!fields) throw new Error("dial.add needs an object of fields");
      return typeApi.addItem(typeId, fields, null, false);
    }
    case "update": {
      if (typeof args.itemId !== "string") throw new Error("dial.update needs an item id");
      const fields = fieldsFrom(args.fields);
      return typeApi.updateItem(typeId, args.itemId, {
        ...(fields ? { fields } : {}),
        ...(typeof args.done === "boolean" ? { done: args.done } : {}),
      }, false);
    }
    case "remove":
      if (typeof args.itemId !== "string") throw new Error("dial.remove needs an item id");
      return typeApi.removeItem(typeId, args.itemId);
    case "move":
      if (typeof args.itemId !== "string" || typeof args.to !== "number") throw new Error("dial.move needs an item id and an index");
      return typeApi.moveItem(typeId, args.itemId, Math.max(0, Math.floor(args.to)));
    case "setState":
      return typeApi.setState(typeId, args.state ?? {});
    case "setStateKey":
      if (typeof args.key !== "string" || !args.key) throw new Error("Missing Type state key");
      return typeApi.setState(typeId, args.value, args.key);
    case "saveImage": {
      if (typeof args.data !== "string") throw new Error("dial.saveImage needs an image");
      const name = await typeApi.importImageData(typeId, args.data);
      try {
        saved[name] = (await loadAsset(`${props.full.assets.replace(/[\\/]+$/, "")}/${name}`)).url;
        void sendData();
      } catch {
        // The name still works once the type reloads.
      }
      return name;
    }
    case "notify":
      await typeApi.allowNotifications().catch(() => {});
      return typeApi.notify(typeId, String(args.title ?? props.full.def.name).slice(0, 200), String(args.body ?? "").slice(0, 1000));
    case "open": {
      const url = String(args.url ?? "");
      if (!/^(https?:\/\/|mailto:)/i.test(url)) throw new Error("dial.open takes an http(s) or mailto link");
      openExternal(url);
      return null;
    }
    default:
      throw new Error(`Unknown request ${op}`);
  }
}

interface FrameMessage { dial?: number; kind?: string; id?: number; op?: string; args?: Record<string, unknown>; level?: string; text?: string; ok?: boolean; value?: unknown; error?: string; revision?: number; checks?: unknown }

async function onMessage(event: MessageEvent) {
  if (event.source !== frame.value?.contentWindow) return;
  const message = event.data as FrameMessage;
  if (!message || typeof message !== "object" || message.dial !== 1) return;
  switch (message.kind) {
    case "ready":
      ready = true;
      return void sendData();
    case "loaded":
      if (!ready || message.revision !== dataRevision) return;
      return typeHost.update(hostId, { loaded: true, version: props.full.appVersion, dataVersion: props.full.dataVersion, checks: message.checks });
    case "log":
      return typeHost.log(hostId, { level: String(message.level ?? "log").slice(0, 16), text: String(message.text ?? "").slice(0, 4000) });
    case "interaction-result":
      if (typeof message.id !== "number") return;
      return typeHost.settle(hostId, message.id, message.ok ? { ok: true, value: message.value ?? null } : { ok: false, error: String(message.error ?? "The script failed") });
    case 'generate': {
      const port = event.ports[0];
      if (!port) return;
      try {
        const text = await requestAction('generate', { prompt: event.data.prompt }, port);
        port.postMessage(text === false ? { cancelled: true } : { text });
      } catch (error) {
        port.postMessage(error instanceof Error && error.name === 'AbortError'
          ? { cancelled: true } : { error: error instanceof Error ? error.message : 'Generation failed' });
      } finally { port.close(); }
      return;
    }
    case "call": {
      if (typeof message.id !== "number" || typeof message.op !== "string") return;
      try {
        const value = await answer(message.op, message.args ?? {});
        post({ kind: "reply", id: message.id, ok: true, value: value === undefined ? null : JSON.parse(JSON.stringify(value)) });
      } catch (error) {
        const text = error instanceof Error ? error.message : String(error);
        typeHost.log(hostId, { level: "error", text: `dial.${message.op} failed: ${text}` });
        post({ kind: "reply", id: message.id, ok: false, error: text });
      }
    }
  }
}

let detach: (() => void) | undefined;
onMounted(() => {
  window.addEventListener("message", onMessage);
  detach = typeHost.attach(hostId, () => frame.value?.parentElement ?? null);
  typeHost.update(hostId, { loaded: false, version: props.full.appVersion, post });
});
onBeforeUnmount(() => {
  pending?.abort();
  window.removeEventListener("message", onMessage);
  ready = false;
  detach?.();
});
</script>

<template>
  <iframe
    ref="frame"
    class="app-frame"
    :style="full.def.layout ? { colorScheme: 'inherit' } : undefined"
    :src="src"
    :sandbox="previewKey ? 'allow-scripts' : 'allow-scripts allow-forms allow-pointer-lock'"
    :allow="previewKey ? `autoplay 'none'; fullscreen 'none'; clipboard-write 'none'; geolocation 'none'` : 'fullscreen; clipboard-write; geolocation'"
    :inert="previewKey ? true : undefined"
    :tabindex="previewKey ? -1 : undefined"
    referrerpolicy="no-referrer"
    :title="full.def.name"
  />
</template>

<style scoped>
.app-frame {
  display: block;
  flex: 1;
  width: 100%;
  min-height: 0;
  border: 0;
  background: transparent;
  color-scheme: normal;
}
</style>
