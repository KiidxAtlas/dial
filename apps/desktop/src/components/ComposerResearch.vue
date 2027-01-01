<script setup lang="ts">
import { computed, ref } from 'vue';
import { showToast } from '../bridge';
import { draftReady, type Draft } from '../draftInput';
import { draftResearch } from '../researchAction';
import { researchDraft, researchModes, researchPrefix, type ResearchMode } from '../researchMode';
import { proposeWebRoutine } from '../routines';
import { typeIdFor } from '../savedTypes';
import type { OpenSnapshot } from '../types';
import { useComposerPopover } from './useComposerPopover';
import Icon from './Icon.vue';

const props = defineProps<{ snap: OpenSnapshot; draft: Draft }>();
const emit = defineEmits<{ focusPrompt: [] }>();
const current = computed(() => researchDraft(props.draft.text));
const usable = computed(() => draftReady(props.draft) && !props.snap.historyLoading && !current.value.topic.trimStart().startsWith('/'));
const single = ref(false);
const ask = ref(false);
const { open, close, escape } = useComposerPopover(props, usable, () => {
  single.value = current.value.single;
  ask.value = current.value.ask;
});
const label = computed(() => current.value.mode?.name ?? 'Auto');
const canFollow = computed(() => !!current.value.topic.trim() && !props.draft.attachments.length && props.snap.connection.state === 'live');

function pick(mode?: ResearchMode) {
  if (!usable.value) return;
  props.draft.text = (mode ? researchPrefix(mode, single.value, ask.value) : '') + current.value.topic;
  close();
  emit('focusPrompt');
}
function follow() {
  if (!usable.value || !canFollow.value) return;
  close();
  if (!proposeWebRoutine([current.value.topic.trim()], props.snap.workspace.root, [], typeIdFor(props.snap.sessionId) ?? '')) {
    showToast('Could not open a routine draft. Close Settings and try again.');
  }
}
function steer(text: string) {
  close();
  draftResearch(text);
}
</script>

<template>
  <div ref="root" class="research" @keydown.esc="escape">
    <button ref="trigger" class="icon-btn" :class="{ on: open || current.mode }" :disabled="!usable"
      :title="`Research: ${label} · Search options and Follow`" :aria-label="`Research: ${label}`"
      :aria-expanded="open" @click.stop="open = !open">
      <Icon name="globe" :size="16" />
    </button>
    <div v-if="open" class="panel" role="group" aria-label="Research options">
      <strong>{{ snap.turnRunning ? 'Steer this turn' : 'Research' }}</strong>
      <div v-if="snap.turnRunning && !draft.attachments.length" class="choices">
        <button class="btn btn-secondary" @click="steer('Prioritize official documentation and flag unsupported claims.')">Official docs first</button>
        <button class="btn btn-secondary" @click="steer('Stop searching and summarize the evidence and gaps so far.')">Summarize now</button>
      </div>
      <button class="choice" :aria-pressed="!current.mode" @click="pick()">Auto <small>Normal chat · search when needed</small></button>
      <div class="detail">For the modes below, limits count direct searches, not provider requests or cost. Search providers see queries. Ask first requires approval for direct searches and page fetches.</div>
      <div class="policies">
        <label>Web searches
          <select class="s-select" v-model="single">
            <option :value="false">Mode budget</option><option :value="true">One quick call</option>
          </select>
        </label>
        <label>Queries
          <select class="s-select" v-model="ask">
            <option :value="false">Public terms</option><option :value="true">Ask first</option>
          </select>
        </label>
      </div>
      <button v-for="mode in researchModes" :key="mode.name" class="choice" :aria-pressed="mode === current.mode" @click="pick(mode)">
        {{ mode.name }} <small>≤ {{ single ? 1 : mode.calls }} {{ single || mode.calls === 1 ? 'call' : 'calls' }} · {{ mode.task }}</small>
      </button>
      <button class="choice" :disabled="!canFollow" @click="follow">Follow
        <small>{{ snap.connection.state !== 'live' ? 'Connect to draft a routine.' : canFollow ? 'Review a recurring public search for this topic. Nothing scheduled yet.' : 'Type a public topic without files to draft a routine.' }}</small>
      </button>
    </div>
  </div>
</template>

<style scoped>
.research { display: flex; }
.panel {
  position: absolute;
  left: 0;
  bottom: calc(100% + var(--pop-gap));
  z-index: var(--z-popover);
  width: min(350px, 100%);
  max-height: min(70vh, max(180px, 100dvh - 220px));
  overflow: auto;
  padding: var(--space-sm);
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
  font-size: var(--text-ui);
}
strong, .detail { display: block; margin: var(--space-sm); }
.choices, .policies { display: flex; flex-wrap: wrap; gap: var(--space-sm); margin: var(--space-sm); }
label { display: grid; gap: var(--space-xs); flex: auto; }
.choice { display: block; width: 100%; text-align: left; padding: var(--space-sm); border-radius: var(--radius-sm); }
.choice[aria-pressed="true"] { background: var(--active); }
.choice:hover:not(:disabled) { background: var(--hover); }
.choice:disabled { opacity: var(--disabled); }
small, .detail, label { font-size: var(--text-sm); color: var(--text-muted); }
small { display: block; }
</style>
