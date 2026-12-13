<script setup lang="ts">
import { computed } from 'vue';
import type { OpenSnapshot } from '../types';
import { draftFor } from '../drafts';
import { draftReady } from '../draftInput';
import { hearingExamples, hearingRoute } from '../hearing';
import { replayStatus } from '../replay';
import { addToPrompt } from '../workspace';

const props = defineProps<{ snap: OpenSnapshot }>();
const emit = defineEmits<{ drafted: [] }>();
const replay = computed(() => props.snap.connection.state === 'live' ? replayStatus.value[props.snap.workspace.root] : undefined);
const examples = computed(() => hearingExamples(replay.value));
const route = computed(() => hearingRoute(props.snap.model, replay.value?.hearing_role));
function draft(example: string) {
  addToPrompt(example);
  emit('drafted');
}
</script>

<template>
  <section class="hearing" aria-label="Hearing">
    <strong>Hearing</strong>
    <p v-if="route">{{ route.main ? 'Chat model' : 'Hearing role' }} · {{ route.model }} · {{ route.local == null ? 'Location unknown' : route.local ? 'Local device or network' : 'Remote' }}</p>
    <p v-else-if="route === null">This chat can’t hear clips. Assign an audio model to Hearing in Roles.</p>
    <p v-else>Audio destination unknown. Check the chat model and Hearing role before sharing.</p>
    <p>Sound lookups require confirmation. Clips go off-device for remote models or network servers. Chat can receive transcripts and descriptions. Sending an attachment shares the audio or transcript separately.</p>
    <template v-if="examples.length">
      <strong>Add to draft</strong>
      <button v-for="example in examples" :key="example" type="button" :disabled="!draftReady(draftFor(snap))" @click="draft(example)">{{ example }}</button>
    </template>
    <p v-else-if="replay?.enabled && !replay.audio && !replay.microphone">Enable Replay sound for computer audio or Replay microphone for nearby voices.</p>
  </section>
</template>

<style scoped>
.hearing { display: grid; gap: var(--space-xs); overflow-wrap: anywhere; }
.hearing p { margin: 0; color: var(--text-muted); }
.hearing button { text-align: left; padding: var(--space-xs) var(--space-sm); border-radius: var(--radius-sm); background: var(--hover); color: var(--text); white-space: normal; }
.hearing button:hover { text-decoration: underline; }
</style>
