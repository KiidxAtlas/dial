import { ref } from "vue";
import { engine, showToast } from "./bridge";
import { rememberRecentModel } from "./modelPreferences";
import type { ModelInfo, ModelOption, OpenSnapshot } from "./types";

const engineNames: Record<string, string> = {
  auto: 'Automatic',
  mlx: 'MLX',
  'mlx-serve': 'MLX-Serve',
  'vllm-mlx': 'vLLM-MLX',
  'llama-cpp': 'llama.cpp',
  atomic: 'Atomic Engine',
  'ik-llama': 'ik_llama.cpp',
  'mistral-rs': 'mistral.rs',
  vllm: 'vLLM',
  sglang: 'SGLang',
  exl3: 'ExLlamaV3',
  'muse-inference': 'Muse Inference',
  'sd-cpp': 'stable-diffusion.cpp',
};
export const sourceBuildEngines = new Set(['atomic', 'ik-llama']);

// Desktop runtime IDs, not model downloads. Doctor uses distinct recipe IDs for MLX and Atomic.
export const inferenceEngines = [
  { id: 'llama-cpp', detail: 'GGUF · CPU and GPU' },
  { id: 'mlx', recipe: 'mlx-runtime', detail: 'MLX · Apple silicon' },
  { id: 'muse-inference', detail: 'Muse Glimmer 1.5 · Apple silicon (macOS 26.2+) or Linux with NVIDIA CUDA' },
  { id: 'mistral-rs', detail: 'GGUF and supported safetensors models' },
  { id: 'atomic', recipe: 'atomic-engine', detail: 'GGUF · Apple silicon with Metal' },
  { id: 'ik-llama', detail: 'GGUF · macOS and Linux' },
  { id: 'mlx-serve', detail: 'MLX · Apple silicon' },
  { id: 'vllm-mlx', detail: 'MLX · Apple silicon' },
  { id: 'vllm', detail: 'Safetensors · Linux' },
  { id: 'sglang', detail: 'Safetensors · Linux' },
  { id: 'exl3', detail: 'EXL3 · NVIDIA CUDA' },
  { id: 'sd-cpp', detail: 'Image generation · Stable Diffusion' },
];

export const engineName = (id: string) => engineNames[id] ?? id;
export function engineOptionLabel(pin: NonNullable<ModelOption['localEngine']>, id: string): string {
  const name = engineName(id);
  const installed = pin.installed;
  if (!installed) return name;
  if (id === 'auto') {
    const def = pin.default;
    if (def && installed[def] === false) {
      return `${name} (${sourceBuildEngines.has(def) ? 'Build' : 'Download'} ${engineName(def)})`;
    }
    return name;
  }
  return installed[id] === false ? `${name} · ${sourceBuildEngines.has(id) ? 'Build' : 'Download'}` : name;
}

export const isCurrentConversationModel = (m: ModelOption, current?: ModelInfo | null) =>
  !!current && m.modelId === current.modelId && (!current.provider || m.provider === current.provider);

/** Both pickers use the same runtime confirmation and session-scoped model change. */
export function useConversationModelChoice(active: () => OpenSnapshot | null) {
  const changingEngine = ref(false);
  const settingUpEngineLabel = ref('');
  async function ensureRuntimeInstalled(pin: NonNullable<ModelOption['localEngine']>, choice: string) {
    const target = choice === 'auto' ? (pin.default ?? '') : choice;
    if (!target) return true;
    const already = pin.installed ? pin.installed[target] !== false : target !== 'atomic';
    if (already) return true;
    settingUpEngineLabel.value = engineName(target);
    try {
      return await engine.setupRuntime(target);
    } finally {
      settingUpEngineLabel.value = '';
    }
  }

  async function choose(m: ModelOption, afterDispatch?: () => void) {
    const initial = active();
    if (!initial || changingEngine.value) return false;
    const sameSession = (snap: OpenSnapshot | null): snap is OpenSnapshot => !!snap &&
      snap.workspace.root === initial.workspace.root && snap.sessionId === initial.sessionId &&
      snap.engineId === initial.engineId && snap.connection.state === initial.connection.state;
    let holdingGuard = true;
    changingEngine.value = true;
    try {
      const pin = m.local ? m.localEngine : null;
      if (pin && initial.connection.state === 'live') {
        const selected = pin.choices.includes(pin.selected) ? pin.selected : (pin.default ?? '');
        const target = selected === 'auto' ? (pin.default ?? '') : selected;
        if (target && pin.installed?.[target] === false) {
          if (!await ensureRuntimeInstalled(pin, selected) || !sameSession(active())) return false;
          await engine.refreshModels(initial);
        }
      }
      const snap = active();
      if (!sameSession(snap)) return false;
      const apply = snap.turnRunning || !!snap.pendingChanges?.model || !isCurrentConversationModel(m, snap.model) || m.local || m.provider === 'mlx';
      const pending = apply ? engine.setModel(snap, m.provider, m.modelId, m.roleReadiness !== undefined) : Promise.resolve(true);
      // A busy tab defers confirmation until the turn ends. Allow another pick to
      // replace its queued edit, but never unlock a later runtime setup on reply.
      if (snap.turnRunning) {
        holdingGuard = false;
        changingEngine.value = false;
      }
      afterDispatch?.();
      const ok = await pending;
      if (ok) rememberRecentModel(m);
      return ok;
    } catch (error) {
      showToast(String(error));
      return false;
    } finally {
      if (holdingGuard) changingEngine.value = false;
    }
  }
  return { choose, changingEngine, settingUpEngineLabel, ensureRuntimeInstalled };
}
