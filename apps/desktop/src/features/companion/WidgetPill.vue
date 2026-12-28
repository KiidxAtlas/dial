<script setup lang="ts">
import { computed, ref } from 'vue';
import WidgetSignal from './WidgetSignal.vue';
import Icon from "../../components/Icon.vue";
import { idle, type View } from './widgetTransport';

const { view, voiceState, liveShare, stopping, unread, hasUpdate, hasDraft, isResearching } = defineProps<{
  view: View;
  voiceState?: string;
  liveShare: boolean;
  canStop: boolean;
  stopping: boolean;
  startingVoice: boolean;
  unread: boolean;
  hasUpdate: boolean;
  hasDraft: boolean;
  isResearching: boolean;
}>();
const emit = defineEmits<{
  expand: [];
  stopLive: [];
  stopVoice: [];
  stop: [];
  drag: [event: MouseEvent];
}>();

const expandButton = ref<HTMLButtonElement>();
defineExpose({ focus: () => expandButton.value?.focus({ preventScroll: true }) });

const live = computed(() => view.live ?? idle);
// No conversation text in the compact surface. Capture controls remain accessible even
// when a question temporarily replaces Stop with Send answer in the full composer.
const pillLabel = computed(() => {
  if (liveShare) return 'Live';
  if (live.value.approval || live.value.question) return 'Review';
  if (view.voice) return live.value.wakeWord ? 'Wake' : voiceState ?? 'Voice';
  if (stopping) return 'Stopping';
  if (live.value.reading) return 'Reading';
  if (live.value.working) return 'Running';
  if (unread) return 'New reply';
  if (hasUpdate) return 'Update';
  if (isResearching) return 'Research';
  return hasDraft ? 'Draft' : 'Dial';
});
</script>

<template>
  <button ref="expandButton" class="pill-open" type="button" aria-expanded="false"
    :aria-label="unread ? 'Expand · new reply' : 'Expand'" aria-describedby="pill-state"
    :title="`Open Companion · ${pillLabel}`" @click="emit('expand')">
    <WidgetSignal :unread="unread" :attention="!!(live.approval || live.question)" />
    <span id="pill-state" role="status">{{ pillLabel }}</span>
    <Icon v-if="!liveShare && !view.voice && !canStop && pillLabel.length <= 5" name="chevronUp" :size="13" />
  </button>
  <button v-if="liveShare" type="button" class="quick-stop screen" aria-label="Stop Live" title="Stop Live" @click="emit('stopLive')"><Icon name="stop" :size="14" /></button>
  <button v-if="view.voice" type="button" class="quick-stop voice" aria-label="Turn microphone off" :title="`${view.voice} · Turn microphone off`"
    :disabled="stopping || startingVoice || view.pttArmed" @click="view.voice && emit('stopVoice')"><Icon name="mic" :size="15" /></button>
  <button v-else-if="canStop && !liveShare" type="button" class="quick-stop" aria-label="Stop" title="Stop" :disabled="stopping" @click="emit('stop')"><Icon name="stop" :size="14" /></button>
  <div class="pill-grip" title="Drag to move" @mousedown.left.prevent="emit('drag', $event)"><span /></div>
</template>

<style scoped>
.pill-open {
  flex: 1; min-width: 0; height: 100%; display: flex; gap: 5px; align-items: center;
  padding: 0 0 0 4px; border-radius: 20px; font: 600 12px/1 var(--font-ui); color: inherit;
}
.pill-open:hover, .pill-grip:hover { background: var(--hover); }
.pill-open .signal { color: var(--accent); }
[data-voice="Listening"] .pill-open .signal { color: var(--voice-listening); }
[data-voice="Thinking"] .pill-open .signal { color: var(--voice-thinking); }
[data-voice="Speaking"] .pill-open .signal { color: var(--voice-speaking); }
.pill-open :deep(svg) { margin-left: auto; color: var(--text-muted); flex: none; }
.pill-open [role=status] { line-height: 1.4; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.pill-grip { display: grid; place-items: center; width: 23px; height: 100%; cursor: grab; border-radius: 0 20px 20px 0; }
.pill-grip:active { cursor: grabbing; }
.pill-grip span { width: 10px; height: 15px; background: radial-gradient(circle, var(--text-faint) 1px, transparent 1.4px) 0 0/5px 5px; }
.quick-stop { flex: none; display: grid; place-items: center; width: 26px; height: 26px; border-radius: 50%; color: var(--text); background: var(--active); }
.quick-stop.screen { color: var(--bg); background: var(--danger); }
.quick-stop.voice { color: var(--on-accent); background: var(--accent); }
.quick-stop:hover { filter: brightness(1.18); }
.folded .pill-open:not(:has(svg)) .signal { width: 16px; gap: 1px; }
.folded .pill-open:not(:has(svg)) { font-size: 11px; gap: 4px; padding-left: 2px; }
/* The pill is a fixed 124px: the longest state name needs the room of two bars and half the grip. */
.folded[data-voice] .pill-open .signal { width: 10px; }
.folded[data-voice] .pill-open .signal :deep(i:nth-child(n+4)) { display: none; }
.folded[data-voice] .pill-open { gap: 3px; }
.folded[data-voice] .pill-grip { width: 14px; }
.folded:has(.quick-stop:not(.voice)) .signal { display: none; }
.folded:has(.quick-stop:not(.voice)) .pill-open { justify-content: center; }
</style>
<style scoped src="./widgetControls.css"></style>
