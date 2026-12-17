import type { Setting } from './types';

export const PERCENT_KEY = 'compaction.threshold_percent';
export const TOKENS_KEY = 'compaction.threshold_tokens';
export const COMPACTION_GROUPS = ['Automatic compaction', 'History & continuation', 'Idle compaction', 'Advanced compaction'];
export const isCompactionSetting = (key: string) => key.startsWith('compaction.');
export const isCompactionThreshold = (key: string) => key === PERCENT_KEY || key === TOKENS_KEY;

export function compactionSection(key: string) {
  if (key === 'compaction.enabled' || isCompactionThreshold(key)) return COMPACTION_GROUPS[0];
  if (['compaction.keep_recent_tokens', 'compaction.mid_turn_enabled', 'compaction.auto_continue'].includes(key)) return COMPACTION_GROUPS[1];
  if (key.startsWith('compaction.idle_')) return COMPACTION_GROUPS[2];
  return COMPACTION_GROUPS[3];
}

export type TriggerMode = 'auto' | 'percent' | 'tokens';
export function triggerMode(percent: unknown, tokens: unknown): TriggerMode {
  // The engine checks fixed tokens first, including for older configs with both fields set.
  return typeof tokens === 'number' ? 'tokens' : typeof percent === 'number' ? 'percent' : 'auto';
}

export function triggerValues(mode: TriggerMode, value: number) {
  return { [PERCENT_KEY]: mode === 'percent' ? value : 'auto', [TOKENS_KEY]: mode === 'tokens' ? value : 'auto' };
}

export function parseTrigger(draft: string, control: Setting['control']): number | undefined {
  const text = draft.trim();
  if (control.type !== 'number' || !/^(?:\d+(?:\.\d+)?|\.\d+)$/.test(text)) return;
  const n = Number(text);
  if (!Number.isFinite(n) || n <= 0 || (control.integer && !Number.isSafeInteger(n))) return;
  if (n < (control.min ?? 0) || n > (control.max ?? Infinity)) return;
  return n;
}
