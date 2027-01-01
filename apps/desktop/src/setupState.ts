// What a new user still has to set up: the welcome checklist (engine, folder, provider) and the
// "Finish setup" card shown in an empty session while no model is ready to answer.
import type { EngineUpdateView, ModelOption, Snapshot } from "./types";

export type StepState = "done" | "next" | "later" | "checking" | "problem";

export interface SetupStep {
  id: "engine" | "folder" | "provider";
  title: string;
  detail: string;
  state: StepState;
}

/** The welcome screen's checklist for the engine check `engine` (`null` until it ran). */
export function welcomeSteps(engine: EngineUpdateView | null): SetupStep[] {
  let state: StepState;
  let detail: string;
  if (!engine) {
    state = "checking";
    detail = "Looking for the Dial engine…";
  } else if (engine.state === "missing") {
    state = "next";
    detail = "Not found on this computer. Install a copy for Desktop to use.";
  } else if (engine.state === "unlaunchable") {
    state = "next";
    detail = `The selected engine could not start: ${engine.error}`;
  } else if (engine.state === "failed") {
    state = "problem";
    detail = `Could not check the engine: ${engine.error}`;
  } else {
    state = "done";
    detail = engine.state === "checked" ? `Dial ${engine.status.current} is installed.` : "Installed.";
  }
  const ready = state === "done";
  return [
    { id: "engine", title: "Dial engine", detail, state },
    { id: "folder", title: "Open a project folder", detail: "Dial works on the files in that folder.", state: ready || state === "problem" ? "next" : "later" },
    { id: "provider", title: "Connect a model", detail: "Your first chat asks for this, or do it now: sign in, add an API key or download a local model.", state: "later" },
  ];
}

type Selection = Pick<ModelOption, 'provider' | 'modelId'> | null;
/** Inventory is evidence of configuration, not a successful inference request. */
export function selectedRoute(selected: Selection, models: ModelOption[]) {
  if (!selected) return 'No model selected';
  if (!selected.provider || !models.length) return 'Model inventory unavailable';
  const route = models.find(m => m.modelId === selected.modelId && m.provider === selected.provider);
  if (route?.local) return 'Downloaded locally';
  if (route?.listed) return 'Listed by provider';
  if (route?.configured) return 'Configured';
  return 'Setup not confirmed';
}
export interface RequestObservation { provider: string; model: string; succeeded: boolean }
export function lastRequestLabel(selected: Selection, request?: RequestObservation | null): string {
  if (!request || !selected?.provider || request.provider !== selected.provider || request.model !== selected.modelId) return 'No matching request result available';
  return request.succeeded ? 'Last observed request succeeded' : 'Last observed request did not complete successfully';
}
export function needsModelSetup(live: boolean, selected: Selection, models: ModelOption[]): boolean {
  return live && (!selected || selectedRoute(selected, models) === 'Setup not confirmed');
}

export type FailureKind = 'auth' | 'not-found' | 'rate-limit' | 'local-oom' | 'local-context' | 'local-load' | 'local-server' | 'unavailable' | 'config' | 'unknown';
export interface FailureDiagnosis {
  kind: FailureKind;
  summary: string;
  action: string;
}

export type LocalFailure = 'memory' | 'context' | 'load' | 'server';
/** What went wrong with a local model, most specific cause first: a server that ran out of memory
 *  also exits, and an oversized prompt can be what exhausted the memory. */
export function localFailure(message: string | null | undefined): LocalFailure | null {
  const text = (message ?? '').toLowerCase();
  if (/\boom\b|out ?of ?memory|(insufficient|not enough|unable to allocate|failed to allocate).{0,40}(memory|buffer|vram)|memory guard|sigkill/.test(text)) return 'memory';
  if (/n_ctx|token limit|context[ _](window|length|size)|(prompt|input|request|tokens?).{0,60}(too (long|large)|exceed).{0,60}(context|tokens?)|exceeds? the (available )?context/.test(text)) return 'context';
  if (/while loading|(failed|unable|could not|couldn.t) to load|(error|failed) loading|unknown model architecture|unsupported model|missing (llama-server|mlx)/.test(text)) return 'load';
  if (/model server|server (exited|stopped)|connection (refused|reset)|econnrefused|broken pipe|address already in use|not running|could not start/.test(text)) return 'server';
  return null;
}
const LOCAL_FAILURES: Record<LocalFailure, FailureDiagnosis> = {
  memory: { kind: 'local-oom', summary: 'The local model ran out of memory.', action: 'Close other apps, lower the context window or choose a smaller model.' },
  context: { kind: 'local-context', summary: 'The chat is too long for this model’s context window.', action: 'Compact the chat or raise the context window.' },
  load: { kind: 'local-load', summary: 'The local model could not be loaded.', action: 'Check that the download is complete and that the engine supports this model.' },
  server: { kind: 'local-server', summary: 'The local model server stopped or could not be reached.', action: 'Restart the model, then try again.' },
};
export const localFailureAdvice = (message: string | null | undefined): FailureDiagnosis | null => {
  const kind = localFailure(message);
  return kind && LOCAL_FAILURES[kind];
};

/** Classify a provider or model failure into a fixed category and actionable next step.
 *  Never echoes raw provider error text so callers can safely log or display the result. */
export function classifyFailure(message: string | null | undefined, local = false): FailureDiagnosis {
  const advice = local ? localFailureAdvice(message) : null;
  if (advice) return advice;
  const text = (message ?? '').toLowerCase();
  if (/\b(401|403|unauthorized|unauthenticated|expired|invalid[_\s-]?api[_\s-]?key|auth)\b/.test(text)) {
    return { kind: 'auth', summary: 'Provider authentication was rejected or expired.', action: 'Reconnect the provider or update its credentials in Providers.' };
  }
  if (/\b(404|not[_\s-]?found|model[_\s-]?not[_\s-]?found|does not exist|no such model)\b/.test(text)) {
    return { kind: 'not-found', summary: 'The selected model or endpoint was not found by the provider.', action: 'Refresh model inventory and verify the model ID and provider endpoint.' };
  }
  if (/\b(429|rate[_\s-]?limit|usage[_\s-]?limit|quota|too many requests)\b/.test(text)) {
    return { kind: 'rate-limit', summary: 'The provider rate or usage limit was reached.', action: 'Wait for the cooldown or switch to another configured model.' };
  }
  if (/\b(502|503|504|overloaded|temporarily unavailable|timeout|timed out|connection refused|econnrefused|network)\b/.test(text)) {
    return { kind: 'unavailable', summary: 'The provider or local server is temporarily unreachable.', action: 'Retry shortly or check provider status and local server health.' };
  }
  if (/\b(invalid config|missing.*base_url|bad request|400|unsupported parameter)\b/.test(text)) {
    return { kind: 'config', summary: 'The model or provider configuration was rejected.', action: 'Review provider settings or restore a saved configuration point.' };
  }
  return { kind: 'unknown', summary: 'The model request did not complete.', action: 'Inspect Health & setup or try another configured model.' };
}

/** A failed turn in a few words. Only causes the message states plainly are named, since any engine
 *  error can end a turn; the original message is always shown beside this. */
export function turnFailure(message: string, local = false): { title: string; action?: string } {
  const { kind, summary, action } = classifyFailure(message, local);
  if (kind.startsWith('local-')) return { title: summary.replace(/\.$/, ''), action };
  switch (kind) {
    case 'auth': return { title: 'The provider rejected your sign-in', action };
    case 'rate-limit': return { title: 'The provider’s usage limit was reached', action };
    case 'unavailable': return { title: 'The model can’t be reached right now', action };
    default: return { title: 'Dial couldn’t finish this answer' };
  }
}

/** Suggest up to `limit` configured alternatives within the same locality boundary.
 *  Never suggests a cloud/remote model when the current selection is local. */
export function verifiedAlternatives(
  selected: (Pick<ModelOption, 'provider' | 'modelId'> & { local?: boolean }) | null,
  models: readonly ModelOption[],
  limit = 3,
): ModelOption[] {
  const current = selected
    ? models.find(m => m.provider === selected.provider && m.modelId === selected.modelId)
    : undefined;
  const stayLocal = Boolean(selected?.local || current?.local);
  return models
    .filter(m => {
      if (selected && m.provider === selected.provider && m.modelId === selected.modelId) return false;
      if (stayLocal) return Boolean(m.local);
      return Boolean(m.local || m.listed || m.configured);
    })
    .slice(0, limit);
}

/** Read-only diagnostics from the selected session. Do not include transcript or error text. */
export function setupAnswers(snap: Snapshot) {
  const { connection, model, context, localLoadFailure: failure } = snap;
  if (connection.state !== 'live' || snap.historyLoading) {
    const answer = connection.state === 'failed' ? `Start failed (${connection.problem}). Check the engine in Updates.`
      : connection.state === 'starting' ? 'The engine is starting.'
      : connection.state === 'preview' ? 'Design preview has no live engine.'
      : connection.state === 'ended' ? 'The engine stopped. Check Updates and reconnect.' : 'The chat is still loading.';
    return [{ question: 'Why can’t I send?', answer }];
  }
  const failed = model && failure && failure.sessionId === snap.sessionId && failure.provider === model.provider && failure.modelId === model.modelId;
  const route = model?.modelId ? `${model.provider || 'Provider not reported'} · ${model.modelId}. ${selectedRoute(model, snap.models)}.`
    : connection.model ? `${connection.model}. Waiting for provider details.` : 'No model selected.';
  const activity = snap.approvals.length ? 'Waiting for approval. Review the request in this chat.'
    : snap.question ? 'Waiting for your answer in this chat.'
    : snap.compacting ? 'Making room in the chat context.'
    : snap.loadingLocalModel ? 'Loading a local model.'
    : snap.turnRunning && snap.waitingForBackground ? 'Waiting for background work to finish.'
    : snap.turnRunning ? 'A turn is running. Check progress in this chat.'
    : failed ? 'The selected local model failed to load. Check Local models or choose another model.'
    : !model?.modelId && !connection.model ? 'Choose a chat model before sending.'
    : snap.canSend ? 'The engine is accepting prompts.' : 'The engine is not accepting prompts. Check Health & setup.';
  const answers = [
    { question: 'What is Dial waiting for?', answer: activity },
    { question: 'Which model is this chat using?', answer: `${route} This can differ from the default. Inventory alone does not prove access.` },
  ];
  if (context) answers.push({ question: 'How much context is in use?', answer: context.window && context.window > 0
    ? `${context.tokens.toLocaleString()} of ${context.window.toLocaleString()} tokens in the effective window (${Math.round(100 * context.tokens / context.window)}%).`
    : `${context.tokens.toLocaleString()} tokens. Window size unavailable.` });
  return answers;
}
